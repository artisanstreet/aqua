#[cfg(windows)]
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::{Rc, Weak};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Once};
use std::time::Duration;
use std::time::Instant as WallInstant;

use aqua_core::{Oklch, Rect};
#[cfg(windows)]
use aqua_gpu_d3d11 as gpu;
#[cfg(target_vendor = "apple")]
use aqua_gpu_metal as gpu;
#[cfg(target_os = "linux")]
use aqua_gpu_vulkan as gpu;
use aqua_graph::{Extent, FramePlan};
#[cfg(windows)]
use aqua_protocol::NativeSurface;
use aqua_protocol::{
    Feedback, FrameId, FrameInputs, FrameReport, GpuBackend, GpuCapabilities, GpuError,
    PresentHint, PresentTimes, RecoveryReport, RenderDiagnostic, SurfaceId, SurfaceTarget,
    UploadBatch, WindowId,
};
use aqua_runtime::RenderSide;
use aqua_text::{SharedFonts, SharedRuns};
use gpu::hal::budget::Visibility;
use gpu::window::{TextureRecovery, WindowBackend, WindowOptions};

use crate::render::host::{DamageSlot, FrameTarget, GpuFrames, RenderStats, Repaint};
#[cfg(windows)]
use crate::render::link::CompositionSink;
use crate::render::link::{InitFactory, RenderContext};
use crate::render::lower::{Lowering, RecoverySignal};
use crate::render::namespace::{namespace_plan, namespace_uploads, Namespaces};
use crate::render::persist::{self, CacheWriter, SerializedPipelines};

static TEXT_SERVICES: Once = Once::new();

type Signals = Rc<RefCell<Vec<(u64, RecoverySignal)>>>;

struct Hub {
    backend: RefCell<WindowBackend>,
    signals: Signals,
    namespaces: RefCell<Namespaces>,
    keys: Cell<u64>,
    hidden: RefCell<HashSet<u64>>,
    pipelines: RefCell<SerializedPipelines>,
    pipeline_writer: RefCell<CacheWriter>,
}

thread_local! {
    static HUB: RefCell<Weak<Hub>> = const { RefCell::new(Weak::new()) };
    static FALLBACK_INDEX: RefCell<CacheWriter> = RefCell::new(persist::fallback_index_writer());
}

#[cfg(windows)]
fn since_process_start() -> Option<Duration> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    }
    .ok()?;
    let ticks = ((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64;
    let since_epoch = Duration::from_nanos(ticks.checked_sub(116_444_736_000_000_000)? * 100);
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .checked_sub(since_epoch)
}

#[cfg(target_os = "linux")]
fn since_process_start() -> Option<Duration> {
    const CLOCK_TICKS_PER_SECOND: u64 = 100;
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let fields: Vec<&str> = stat.get(stat.rfind(')')? + 2..)?.split(' ').collect();
    let started_ticks: u64 = fields.get(19)?.parse().ok()?;
    let uptime = std::fs::read_to_string("/proc/uptime").ok()?;
    let uptime: f64 = uptime.split(' ').next()?.parse().ok()?;
    Duration::from_secs_f64(uptime).checked_sub(Duration::from_millis(
        started_ticks * 1000 / CLOCK_TICKS_PER_SECOND,
    ))
}

#[cfg(target_vendor = "apple")]
fn since_process_start() -> Option<Duration> {
    crate::native::platform::shell::since_process_start()
}

static STARTUP_LINES: std::sync::Mutex<Vec<(f64, String)>> = std::sync::Mutex::new(Vec::new());

fn process_ms() -> f64 {
    since_process_start().map_or(0.0, |elapsed| elapsed.as_secs_f64() * 1000.0)
}

fn record_startup(line: impl FnOnce(f64) -> String) {
    let at = process_ms();
    STARTUP_LINES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push((at, line(at)));
}

fn flush_startup_lines() {
    let mut lines = std::mem::take(
        &mut *STARTUP_LINES
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    );
    #[cfg(windows)]
    lines.extend(gpu::stages::drain());
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    lines.iter().for_each(|(_, line)| eprintln!("{line}"));
}

fn startup_marks_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("AQUA_PROFILE").is_some_and(|value| value == "1"))
}

pub fn startup_mark(label: &str) {
    if crate::mem_probe::memory_report_enabled() {
        eprintln!("aqua-stage {label} {}", crate::mem_probe::stage_summary());
    }
    if startup_marks_enabled() {
        record_startup(|at| format!("aqua-startup {label} process_ms={at:.1}"));
    }
}

fn stage_nth(label: &str, counter: &std::sync::atomic::AtomicU32, limit: u32) {
    if crate::mem_probe::memory_report_enabled() {
        let n = counter.fetch_add(1, Ordering::Relaxed) + 1;
        if n <= limit {
            startup_mark(&format!("{label}_{n}"));
        }
    }
}

fn window_options() -> WindowOptions {
    let options = WindowOptions::from_env();
    #[cfg(windows)]
    let options = WindowOptions {
        gpu_timing: crate::profile::requested(),
        ..options
    };
    #[cfg(target_os = "linux")]
    let options = WindowOptions {
        compiler: gpu::scene::ShaderCompiler::Disabled,
        scene: gpu::scene::SceneOptions {
            timestamps: crate::profile::requested(),
            ..options.scene
        },
        ..options
    };
    #[cfg(target_vendor = "apple")]
    let options = WindowOptions {
        compiler: gpu::scene::ShaderCompiler::Disabled,
        readable_surface: false,
        scene: gpu::scene::SceneOptions {
            timestamps: crate::profile::requested(),
            ..options.scene
        },
        ..options
    };
    #[cfg(windows)]
    let options = match std::env::var_os("AQUA_D3D11_PREVENT_THREADING") {
        None => WindowOptions {
            device: options.device.with_prevent_internal_threading(true),
            ..options
        },
        Some(_) => options,
    };
    options
}

#[cfg(any(windows, target_vendor = "apple"))]
pub fn prewarm() {
    startup_mark("prewarm_start");
    WindowBackend::begin_early(window_options(), persist::load_pipeline_cache);
}

#[cfg(target_os = "linux")]
pub fn prewarm() {
    startup_mark("prewarm_start");
}

#[cfg(windows)]
fn open_backend() -> Result<WindowBackend, String> {
    match WindowBackend::take_early().and_then(Result::ok) {
        Some(backend) => Ok(backend),
        None => {
            let cache = persist::load_pipeline_cache();
            WindowBackend::with_pipeline_cache(window_options(), cache.as_deref())
                .map_err(|e| e.to_string())
        }
    }
}

#[cfg(target_vendor = "apple")]
fn open_backend() -> Result<WindowBackend, String> {
    WindowBackend::take_early()
        .unwrap_or_else(|| {
            let cache = persist::load_pipeline_cache();
            WindowBackend::with_pipeline_cache(window_options(), cache.as_deref())
        })
        .map_err(|error| error.to_string())
}

#[cfg(target_os = "linux")]
fn open_backend() -> Result<WindowBackend, String> {
    let cache = persist::load_pipeline_cache();
    WindowBackend::with_pipeline_cache(window_options(), cache.as_deref())
        .map_err(|e| e.to_string())
}

fn shared_hub(fonts: &SharedFonts) -> Result<Rc<Hub>, String> {
    if let Some(hub) = HUB.with(|slot| slot.borrow().upgrade()) {
        return Ok(hub);
    }
    TEXT_SERVICES.call_once(|| {
        persist::start_text_services(fonts);
    });
    startup_mark("hub_begin");
    let device_started = std::time::Instant::now();
    let backend = open_backend()?;
    Ok(register_hub(backend, device_started))
}

fn register_hub(mut backend: WindowBackend, device_started: WallInstant) -> Rc<Hub> {
    if crate::profile::enabled() {
        record_startup(|at| {
            format!(
                "aqua-startup device_wait device_ms={:.1} process_ms={at:.1}",
                device_started.elapsed().as_secs_f64() * 1000.0
            )
        });
    }
    startup_mark("device_ready");
    let signals: Signals = Rc::default();
    let fan_out = signals.clone();
    backend.set_recovery_listener(Box::new(move |notice| {
        if notice.textures == TextureRecovery::HostMustReupload {
            fan_out
                .borrow()
                .iter()
                .for_each(|(_, signal)| signal.textures_lost());
        }
    }));
    let hub = Rc::new(Hub {
        backend: RefCell::new(backend),
        signals,
        namespaces: RefCell::default(),
        keys: Cell::new(0),
        hidden: RefCell::default(),
        pipelines: RefCell::default(),
        pipeline_writer: RefCell::new(CacheWriter::new(persist::pipeline_cache_path())),
    });
    HUB.with(|slot| *slot.borrow_mut() = Rc::downgrade(&hub));
    hub
}

#[cfg(any(target_os = "linux", target_vendor = "apple"))]
struct PipelineCounts {
    compiled: u32,
    loaded: u32,
}

pub struct WindowHandle {
    hub: Rc<Hub>,
    key: u64,
    namespace: u32,
    generation: u32,
    capabilities: GpuCapabilities,
    damage: DamageSlot,
    presenting: Option<Vec<Rect>>,
    profile_mark: Cell<Option<(u32, u32, u64)>>,
}

impl WindowHandle {
    fn join(hub: Rc<Hub>, signal: RecoverySignal, damage: DamageSlot) -> Result<Self, String> {
        let namespace = hub
            .namespaces
            .borrow_mut()
            .acquire()
            .ok_or("too many windows share this device")?;
        let key = hub.keys.get();
        hub.keys.set(key + 1);
        hub.signals.borrow_mut().push((key, signal));
        let (generation, capabilities) = {
            let backend = hub.backend.borrow();
            (backend.generation(), backend.capabilities().clone())
        };
        Ok(Self {
            hub,
            key,
            namespace,
            generation,
            capabilities,
            damage,
            presenting: None,
            profile_mark: Cell::new(None),
        })
    }

    fn release_idle(&mut self) {
        let release = gpu::hal::budget::Trim {
            shrink_upload_ring: true,
            free_transients: true,
            evict_idle_resources: true,
        };
        let ledger = std::env::var_os("AQUA_LEDGER").is_some();
        if ledger {
            self.print_ledger("before-release");
        }
        #[cfg(windows)]
        if let Err(error) = self.hub.backend.borrow_mut().trim(release) {
            eprintln!("aqua: idle release failed: {error}");
        }
        #[cfg(any(target_os = "linux", target_vendor = "apple"))]
        self.hub.backend.borrow_mut().trim(release);
        self.report_memory();
        if ledger {
            self.print_ledger("after-release");
        }
    }

    fn trim_driver(&mut self) {
        let trim = gpu::hal::budget::Trim {
            shrink_upload_ring: true,
            free_transients: false,
            evict_idle_resources: true,
        };
        #[cfg(windows)]
        if let Err(error) = self.hub.backend.borrow_mut().trim(trim) {
            eprintln!("aqua: driver trim failed: {error}");
        }
        #[cfg(any(target_os = "linux", target_vendor = "apple"))]
        self.hub.backend.borrow_mut().trim(trim);
    }

    fn print_ledger(&self, label: &str) {
        let backend = self.hub.backend.borrow();
        #[cfg(windows)]
        let (source, usage) = (
            "dxgi_usage_mib",
            backend
                .memory_breakdown()
                .map_or(0, |memory| memory.local_usage),
        );
        #[cfg(target_os = "linux")]
        let (source, usage) = (
            match backend.memory_budget().source {
                gpu::hal::budget::BudgetSource::Driver => "vulkan_budget_usage_mib",
                gpu::hal::budget::BudgetSource::Estimated => "vulkan_ledger_usage_mib",
            },
            backend.memory_breakdown().local_usage,
        );
        #[cfg(target_vendor = "apple")]
        let (source, usage) = (
            "metal_allocated_mib",
            backend.memory_breakdown().local_usage,
        );
        eprintln!(
            "aqua-ledger {label} {source}={:.2} {}",
            usage as f64 / 1048576.0,
            backend.ledger().render()
        );
    }

    fn shares_current_device(&self) -> bool {
        self.hub.backend.borrow().generation() == self.generation
    }

    fn require_current_device(&mut self) -> Result<(), GpuError> {
        match self.shares_current_device() {
            true => Ok(()),
            false => {
                self.presenting = None;
                Err(GpuError::DeviceFailure(
                    "device was recovered for another window".into(),
                ))
            }
        }
    }

    fn profile_backend(&self) {
        if !crate::profile::sampling() {
            self.profile_mark.set(None);
            return;
        }
        let backend = self.hub.backend.borrow();
        #[cfg(windows)]
        let pipelines = backend.pipeline_stats().unwrap_or_default();
        #[cfg(windows)]
        let resident = backend
            .persistent_stats()
            .map_or(0, |stats| stats.resident_bytes);
        #[cfg(any(target_os = "linux", target_vendor = "apple"))]
        let pipelines = PipelineCounts {
            compiled: backend.pipeline_stats().compiled,
            #[cfg(target_os = "linux")]
            loaded: 0,
            #[cfg(target_vendor = "apple")]
            loaded: backend.pipeline_stats().loaded,
        };
        #[cfg(any(target_os = "linux", target_vendor = "apple"))]
        let resident = backend.persistent_stats().resident_bytes;
        let since =
            self.profile_mark
                .replace(Some((pipelines.compiled, pipelines.loaded, resident)));
        if let Some((compiled, loaded, before)) = since {
            use aqua_protocol::probe::{count, Metric};
            count(
                Metric::PsoCompiled,
                u64::from(pipelines.compiled.saturating_sub(compiled)),
            );
            count(
                Metric::PsoLoaded,
                u64::from(pipelines.loaded.saturating_sub(loaded)),
            );
            count(Metric::AtlasGrowthBytes, resident.saturating_sub(before));
        }
        crate::profile::note(|| {
            #[cfg(not(target_vendor = "apple"))]
            let passes: Vec<String> = backend
                .gpu_pass_times()
                .iter()
                .map(|pass| format!("{}={:.3}", pass.label, pass.duration.as_secs_f64() * 1000.0))
                .collect();
            let phases = backend.phases();
            #[cfg(target_vendor = "apple")]
            {
                format!(
                "metal gpu_ms={:.3} passes_ms=[{}] slot_wait_us={} acquire_us={} resize_us={} late_pso={:?} window={:?}",
                backend
                    .gpu_frame_time()
                    .map_or(0.0, |time| time.as_secs_f64() * 1000.0),
                pass_summary(backend.gpu_pass_timing()),
                phases.slot_wait.as_micros(),
                phases.acquire.as_micros(),
                phases.resize.as_micros(),
                backend.late_pipelines(),
                backend.stats()
            )
            }
            #[cfg(target_os = "linux")]
            {
                format!(
                "vulkan gpu_ms={:.3} passes_ms=[{}] slot_wait_us={} acquire_us={} resize_us={} late_pso={:?} window={:?}",
                backend
                    .gpu_frame_time()
                    .map_or(0.0, |time| time.as_secs_f64() * 1000.0),
                passes.join(","),
                phases.slot_wait.as_micros(),
                phases.acquire.as_micros(),
                phases.resize.as_micros(),
                backend.late_pipelines(),
                backend.stats()
            )
            }
            #[cfg(windows)]
            {
                format!(
                "d3d11 gpu_ms={:.3} passes_ms=[{}] slot_wait_us={} reserve_us={} resize_us={} transients_recreated={} late_pso={:?} window={:?}",
                backend
                    .gpu_frame_time()
                    .map_or(0.0, |time| time.as_secs_f64() * 1000.0),
                passes.join(","),
                phases.slot_wait.as_micros(),
                phases.reserve.as_micros(),
                phases.resize.as_micros(),
                phases.reserve_created,
                backend.late_pipelines(),
                backend.stats()
            )
            }
        });
    }

    fn set_hidden(&self, hidden: bool) -> bool {
        let all_hidden = {
            let mut set = self.hub.hidden.borrow_mut();
            match hidden {
                true => set.insert(self.key),
                false => set.remove(&self.key),
            };
            !set.is_empty() && set.len() >= self.sharers()
        };
        let visibility = match all_hidden {
            true => Visibility::Hidden,
            false => Visibility::Visible,
        };
        #[cfg(windows)]
        {
            match self.hub.backend.borrow_mut().set_visibility(visibility) {
                Ok(trim) => trim.evict_idle_resources,
                Err(error) => {
                    eprintln!("aqua: visibility change failed: {error}");
                    false
                }
            }
        }
        #[cfg(any(target_os = "linux", target_vendor = "apple"))]
        {
            self.hub
                .backend
                .borrow_mut()
                .set_visibility(visibility)
                .evict_idle_resources
        }
    }

    fn repaint_bounds(&self, surface: SurfaceId, damage: &[Rect]) -> Option<Rect> {
        self.hub.backend.borrow().repaint_bounds(surface, damage)
    }

    #[cfg(windows)]
    fn service_budget(&self) -> bool {
        match self.hub.backend.borrow_mut().service_budget() {
            Ok(Some(status)) => status.applied.evict_idle_resources,
            Ok(None) => false,
            Err(error) => {
                eprintln!("aqua: budget service failed: {error}");
                false
            }
        }
    }

    #[cfg(target_vendor = "apple")]
    fn service_budget(&self) -> bool {
        let mut backend = self.hub.backend.borrow_mut();
        backend.service_budget();
        backend.memory_budget().is_some_and(|budget| {
            gpu::hal::budget::pressure(budget) == gpu::hal::budget::Pressure::Hard
        })
    }

    #[cfg(target_os = "linux")]
    fn service_budget(&self) -> bool {
        let mut backend = self.hub.backend.borrow_mut();
        backend.service_budget();
        gpu::hal::budget::pressure(backend.memory_budget()) == gpu::hal::budget::Pressure::Hard
    }

    fn finish_startup(&self) {
        self.hub.backend.borrow_mut().finish_startup();
    }

    #[cfg(any(windows, target_vendor = "apple"))]
    fn startup_pending(&self) -> bool {
        self.hub.backend.borrow().startup_pending()
    }

    #[cfg(target_os = "linux")]
    fn startup_pending(&self) -> bool {
        false
    }

    #[cfg(windows)]
    fn startup_step(&self) {
        self.hub.backend.borrow_mut().startup_step();
    }

    #[cfg(target_vendor = "apple")]
    fn startup_step(&self) {
        if let Err(error) = self.hub.backend.borrow_mut().startup_step() {
            eprintln!("aqua: warming a pipeline after startup failed: {error}");
        }
    }

    #[cfg(target_os = "linux")]
    fn startup_step(&self) {}

    fn save_pipelines(&self) {
        let revision = self.hub.backend.borrow_mut().pipeline_revision();
        let changed = self
            .hub
            .pipelines
            .borrow_mut()
            .changed(revision, || self.hub.backend.borrow().pipeline_cache());
        self.hub.pipeline_writer.borrow_mut().save(changed);
    }

    #[cfg(target_os = "linux")]
    fn settle_surface(&mut self, surface: SurfaceId) -> bool {
        match self.hub.backend.borrow_mut().settle_surface(surface) {
            Ok(changed) => changed,
            Err(error) => {
                eprintln!("aqua: swapchain settle failed: {error}");
                true
            }
        }
    }

    #[cfg(target_vendor = "apple")]
    fn settle_surface(&mut self, surface: SurfaceId) -> bool {
        self.owed_frame_in(surface).is_some()
    }

    fn owed_frame_in(&self, surface: SurfaceId) -> Option<Duration> {
        match self.shares_current_device() {
            true => self.drawable_owed_in(surface),
            false => Some(Duration::ZERO),
        }
    }

    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    fn drawable_owed_in(&self, surface: SurfaceId) -> Option<Duration> {
        self.hub
            .backend
            .borrow()
            .owed_frame_in(surface)
            .expect("invariant: a window target's surface lives as long as the target")
    }

    #[cfg(windows)]
    fn drawable_owed_in(&self, _surface: SurfaceId) -> Option<Duration> {
        None
    }

    #[cfg(windows)]
    fn settle_surface(&mut self, surface: SurfaceId) -> bool {
        match self.hub.backend.borrow_mut().settle_surface(surface) {
            Ok(changed) => changed,
            Err(error) => {
                eprintln!("aqua: swapchain settle failed: {error}");
                true
            }
        }
    }

    fn plot_memory(&self) {
        let backend = self.hub.backend.borrow();
        #[cfg(windows)]
        match backend.memory_breakdown() {
            Ok(memory) => plot_all(&[
                ("gpu local usage", memory.local_usage),
                ("gpu local budget", memory.local_budget),
                ("gpu non-local usage", memory.non_local_usage),
                ("gpu unattributed", memory.unattributed()),
                ("gpu swapchains", memory.swapchain_bytes),
                ("gpu transient heap", memory.transient_heap_bytes),
                ("gpu frame uploads", memory.frame_upload_bytes),
                ("gpu scene uploads", memory.scene_upload_bytes),
                ("gpu atlas", memory.atlas_resident_bytes),
                ("gpu surface mirrors", memory.surface_mirror_bytes),
            ]),
            Err(error) => crate::profile::note(|| format!("gpu memory unreadable: {error}")),
        }
        #[cfg(target_os = "linux")]
        {
            let memory = backend.memory_breakdown();
            plot_all(&[
                ("gpu local usage", memory.local_usage),
                ("gpu local budget", memory.local_budget),
                ("gpu unattributed", memory.unattributed()),
                ("gpu swapchains", memory.swapchain_bytes),
                ("gpu transient heap", memory.transient_heap_bytes),
                ("gpu frame uploads", memory.frame_upload_bytes),
                ("gpu atlas", memory.atlas_resident_bytes),
                ("gpu surface mirrors", memory.surface_mirror_bytes),
            ]);
        }
        #[cfg(target_vendor = "apple")]
        {
            let memory = backend.memory_breakdown();
            plot_all(&[
                ("gpu local usage", memory.local_usage),
                ("gpu local budget", memory.local_budget),
                ("gpu unattributed", memory.unattributed()),
                ("gpu drawables", memory.drawable_bytes),
                ("gpu canvases", memory.canvas_bytes),
                ("gpu transient heap", memory.transient_heap_bytes),
                ("gpu frame uploads", memory.frame_upload_bytes),
                ("gpu atlas", memory.atlas_resident_bytes),
            ]);
        }
        for entry in backend.ledger().entries {
            crate::profile::plot_bytes(&format!("gpu ledger {}", entry.label), entry.line.bytes);
        }
        match crate::mem_probe::process_memory() {
            Ok(process) => plot_all(&[
                ("process private", process.private),
                ("process working set", process.working_set),
            ]),
            Err(error) => crate::profile::note(|| format!("process memory unreadable: {error}")),
        }
        match crate::mem_probe::process_heap() {
            Ok(heap) => plot_all(&[
                ("process heap allocated", heap.allocated),
                ("process heap committed", heap.committed),
            ]),
            Err(error) => crate::profile::note(|| format!("process heap unreadable: {error}")),
        }
    }

    fn report_memory(&self) {
        if !crate::mem_probe::memory_report_enabled() {
            return;
        }
        #[cfg(windows)]
        let memory = self.hub.backend.borrow().memory_breakdown().ok();
        #[cfg(any(target_os = "linux", target_vendor = "apple"))]
        let memory = Some(self.hub.backend.borrow().memory_breakdown());
        if let Some(memory) = memory {
            eprintln!(
                "aqua-gpu-memory: {memory:?} unattributed={} heap={:?}",
                memory.unattributed(),
                crate::mem_probe::process_heap()
            );
            eprintln!(
                "aqua-gpu-ledger: {}",
                self.hub.backend.borrow().ledger().render()
            );
        }
    }

    #[cfg(windows)]
    fn generation(&self) -> u32 {
        self.generation
    }

    #[cfg(target_os = "linux")]
    fn adapters_exhausted(&self) -> bool {
        matches!(
            self.hub.backend.borrow().recovery(),
            gpu::window::Recovery::Exhausted { .. }
        )
    }

    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    fn inject_removal(&self) {
        self.hub.backend.borrow().inject_device_removal();
    }

    #[cfg(windows)]
    fn inject_removal(&self) {
        if let Err(error) = self.hub.backend.borrow().inject_device_removal() {
            eprintln!("aqua: device removal injection failed: {error}");
        }
    }

    fn incremental_present(&self) -> bool {
        self.hub.backend.borrow().incremental_present()
    }

    fn sharers(&self) -> usize {
        Rc::strong_count(&self.hub)
    }

    #[cfg(windows)]
    fn composition_content(&self, surface: SurfaceId) -> Result<windows::core::IUnknown, GpuError> {
        self.hub.backend.borrow().composition_content(surface)
    }

    #[cfg(windows)]
    pub(crate) fn device_generation(&self) -> u32 {
        self.hub.backend.borrow().generation()
    }

    #[cfg(windows)]
    pub(crate) fn create_layer_surface(
        &mut self,
        window: WindowId,
        extent: Extent,
    ) -> Result<SurfaceId, GpuError> {
        self.hub
            .backend
            .borrow_mut()
            .create_composition_surface(window, extent)
    }

    #[cfg(windows)]
    pub(crate) fn layer_content(
        &self,
        surface: SurfaceId,
    ) -> Result<windows::core::IUnknown, GpuError> {
        self.composition_content(surface)
    }
}

#[cfg(windows)]
fn compositor_layers(
    hwnd: isize,
    window: WindowId,
) -> impl FnMut(&mut WindowHandle, Vec<aqua_transport::MotionLayer>) -> Result<(), GpuError> {
    let mut overlay: Option<super::overlay::Overlay> = None;
    move |backend, layers| {
        let overlay = match (&mut overlay, layers.is_empty()) {
            (Some(overlay), _) => overlay,
            (None, true) => return Ok(()),
            (None, false) => overlay.insert(super::overlay::Overlay::create(
                hwnd,
                window,
                backend.device_generation(),
            )?),
        };
        overlay.compose(backend, layers)
    }
}

#[cfg(target_vendor = "apple")]
fn pass_summary(timing: &gpu::scene::PassTiming) -> String {
    use gpu::scene::PassTiming;
    match timing {
        PassTiming::Off => "off".into(),
        PassTiming::Unsupported(reason) => format!("unsupported: {reason}"),
        PassTiming::Measured { passes, unmeasured } => passes
            .iter()
            .map(|pass| format!("{}={:.3}", pass.label, pass.duration.as_secs_f64() * 1000.0))
            .chain((*unmeasured > 0).then(|| format!("unmeasured={unmeasured}")))
            .collect::<Vec<_>>()
            .join(","),
    }
}

#[cfg(target_vendor = "apple")]
const PULSE_SAMPLES: u32 = 32;

#[cfg(target_vendor = "apple")]
fn lifted(layer: aqua_transport::MotionLayer) -> gpu::window::overlay::Lifted {
    use gpu::window::overlay::{Lifted, Motion, OverlayKey};
    let motion = match layer.motion {
        aqua_transport::LayerMotion::Breathing(breathing) => {
            let period = f64::from(breathing.period_ms.max(1)) / 1000.0;
            let cycle = aqua_motion::Cycle::Pulse {
                period,
                floor: breathing.floor,
            };
            Motion::Breathing {
                period: Duration::from_secs_f64(period),
                opacity: (0..=PULSE_SAMPLES)
                    .map(|sample| {
                        cycle.value(period * f64::from(sample) / f64::from(PULSE_SAMPLES))
                    })
                    .collect(),
            }
        }
        aqua_transport::LayerMotion::Turning { period_ms, center } => Motion::Turning {
            period: Duration::from_millis(u64::from(period_ms.max(1))),
            center,
        },
    };
    Lifted {
        key: OverlayKey {
            index: layer.key.index,
            generation: layer.key.generation,
        },
        origin: layer.origin,
        extent: layer.extent,
        clip: layer.clip,
        motion,
        commands: layer.commands,
    }
}

#[cfg(target_vendor = "apple")]
struct OverlayDevice<'a> {
    handle: &'a mut WindowHandle,
    lease: &'a crate::native::platform::shell::LayerLease,
}

#[cfg(target_vendor = "apple")]
impl gpu::window::overlay::OverlayHost for OverlayDevice<'_> {
    fn generation(&self) -> u32 {
        self.handle.hub.backend.borrow().generation()
    }

    fn create_surface(
        &mut self,
        layer: gpu::window::overlay::ContentLayer,
        extent: Extent,
    ) -> Result<SurfaceId, GpuError> {
        let target = gpu::window::LayerTarget {
            window: self.lease.window(),
            layer,
            extent,
        };
        self.handle.hub.backend.borrow_mut().create_layer_surface(
            target,
            gpu::window::Alpha::Premultiplied,
            Box::new(super::pacer_apple::LayerPacer(self.lease.clone())),
        )
    }

    fn render(
        &mut self,
        surface: SurfaceId,
        extent: Extent,
        commands: &[aqua_graph::PaintCommand],
    ) -> Result<(), GpuError> {
        let limits = self.handle.capabilities().plan_limits();
        let plan = aqua_graph::plan_paint_with(extent, Oklch::TRANSPARENT, commands, limits)
            .map_err(GpuError::PlanRejected)?;
        self.handle
            .wait_for_frame_slot_with_hint(surface, PresentHint::Vsync)?;
        if self.handle.defer_unavailable_frame(surface) {
            return Err(GpuError::DeviceFailure(format!(
                "compositor layer surface {} has no drawable after a bounded wait",
                surface.0
            )));
        }
        self.handle.execute(&plan, &FrameInputs::new(surface))?;
        self.handle.present(surface, PresentHint::Immediate)?;
        Ok(())
    }

    fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), GpuError> {
        self.handle.destroy_surface(surface)
    }
}

#[cfg(target_vendor = "apple")]
fn compositor_layers(
    lease: crate::native::platform::shell::LayerLease,
) -> impl FnMut(&mut WindowHandle, Vec<aqua_transport::MotionLayer>) -> Result<(), GpuError> {
    let mut overlay: Option<gpu::window::overlay::Overlay> = None;
    move |backend, layers| {
        let overlay = match (&mut overlay, layers.is_empty()) {
            (Some(overlay), _) => overlay,
            (None, true) => return Ok(()),
            (None, false) => {
                let hub = Rc::downgrade(&backend.hub);
                overlay.insert(gpu::window::overlay::Overlay::new(
                    lease.layer(),
                    backend.hub.backend.borrow().generation(),
                    move |surface| {
                        if let Some(hub) = hub.upgrade()
                            && let Err(error) = hub.backend.borrow_mut().destroy_surface(surface)
                        {
                            eprintln!("aqua: releasing Metal layer {}: {error}", surface.0);
                        }
                    },
                ))
            }
        };
        let scale = lease.geometry().scale;
        let mut device = OverlayDevice {
            handle: backend,
            lease: &lease,
        };
        overlay.compose(&mut device, layers.into_iter().map(lifted).collect(), scale)
    }
}

impl Drop for WindowHandle {
    fn drop(&mut self) {
        self.hub.namespaces.borrow_mut().release(self.namespace);
        self.hub
            .signals
            .borrow_mut()
            .retain(|(key, _)| *key != self.key);
        self.hub.hidden.borrow_mut().remove(&self.key);
    }
}

impl GpuBackend for WindowHandle {
    type Error = GpuError;

    fn capabilities(&self) -> &GpuCapabilities {
        &self.capabilities
    }

    fn create_surface(&mut self, target: SurfaceTarget) -> Result<SurfaceId, GpuError> {
        let created = self.hub.backend.borrow_mut().create_surface(target);
        startup_mark("surface_created");
        created
    }

    fn upload(&mut self, mut batch: UploadBatch) -> Result<(), GpuError> {
        self.require_current_device()?;
        namespace_uploads(self.namespace, &mut batch);
        let uploaded = self.hub.backend.borrow_mut().upload(batch);
        static UPLOADS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        stage_nth("uploaded", &UPLOADS, 6);
        uploaded
    }

    fn execute(&mut self, plan: &FramePlan, inputs: &FrameInputs) -> Result<FrameReport, GpuError> {
        self.require_current_device()?;
        let damage = self.damage.borrow_mut().take();
        let shifted;
        let plan = match self.namespace {
            0 => plan,
            namespace => {
                let mut copy = plan.clone();
                namespace_plan(namespace, &mut copy);
                shifted = copy;
                &shifted
            }
        };
        let mut backend = self.hub.backend.borrow_mut();
        let result = match damage {
            Some(rects) => {
                let report = backend.execute_damaged(plan, inputs, &rects)?;
                self.presenting = Some(rects);
                Ok(report)
            }
            None => {
                self.presenting = None;
                backend.execute(plan, inputs)
            }
        };
        static EXECUTES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        stage_nth("executed", &EXECUTES, 8);
        result
    }

    fn present(&mut self, surface: SurfaceId, hint: PresentHint) -> Result<PresentTimes, GpuError> {
        self.require_current_device()?;
        let mut backend = self.hub.backend.borrow_mut();
        match self.presenting.take() {
            Some(rects) => backend.present_with_damage(surface, hint, &rects),
            None => backend.present(surface, hint),
        }
    }

    fn recover(&mut self) -> Result<RecoveryReport, GpuError> {
        let mut backend = self.hub.backend.borrow_mut();
        self.presenting = None;
        if backend.generation() == self.generation {
            let report = backend.recover()?;
            self.generation = backend.generation();
            self.capabilities = backend.capabilities().clone();
            return Ok(report);
        }
        self.generation = backend.generation();
        self.capabilities = backend.capabilities().clone();
        Ok(RecoveryReport {
            rebuilt_surfaces: 1,
        })
    }

    fn resize_surface(&mut self, surface: SurfaceId, extent: Extent) -> Result<(), GpuError> {
        self.hub
            .backend
            .borrow_mut()
            .resize_surface(surface, extent)
    }

    fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), GpuError> {
        self.hub.backend.borrow_mut().destroy_surface(surface)
    }

    fn wait_for_frame_slot(&mut self, surface: SurfaceId) -> Result<(), GpuError> {
        self.hub.backend.borrow_mut().wait_for_frame_slot(surface)
    }

    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    fn defer_unavailable_frame(&mut self, surface: SurfaceId) -> bool {
        self.hub
            .backend
            .borrow_mut()
            .defer_unavailable_frame(surface)
    }

    fn wait_for_frame_slot_with_hint(
        &mut self,
        surface: SurfaceId,
        hint: PresentHint,
    ) -> Result<(), GpuError> {
        self.hub
            .backend
            .borrow_mut()
            .wait_for_frame_slot_with_hint(surface, hint)
    }

    fn present_with_damage(
        &mut self,
        surface: SurfaceId,
        hint: PresentHint,
        damage: &[Rect],
    ) -> Result<PresentTimes, GpuError> {
        self.hub
            .backend
            .borrow_mut()
            .present_with_damage(surface, hint, damage)
    }
}

#[cfg(windows)]
pub struct CompositionContent(pub windows::core::IUnknown);

#[cfg(windows)]
unsafe impl Send for CompositionContent {}

#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "linux")]
use wayland::WindowDevice;

#[cfg(not(target_os = "linux"))]
type WindowDevice = WindowHandle;

#[cfg(not(target_os = "linux"))]
impl WindowHandle {
    fn driver(&self) -> Option<&Self> {
        Some(self)
    }

    fn driver_mut(&mut self) -> Option<&mut Self> {
        Some(self)
    }
}

struct WindowTarget {
    stats: Arc<RenderStats>,
    frames: GpuFrames<WindowDevice>,
    surface: SurfaceId,
    #[cfg(windows)]
    composition: Option<CompositionSink>,
    #[cfg(windows)]
    delivered: Option<u32>,
    announced: bool,
    viewport: Option<(aqua_core::Size, f32)>,
    settle_at: Option<WallInstant>,
    startup_trim_at: Option<WallInstant>,
}

impl WindowTarget {
    #[cfg(windows)]
    fn composed(&self) -> bool {
        self.composition.is_some()
    }

    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    fn composed(&self) -> bool {
        false
    }

    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    fn deliver_composition(&mut self) {}

    #[cfg(windows)]
    fn deliver_composition(&mut self) {
        let Some(sink) = self.composition.as_ref() else {
            return;
        };
        let generation = self.frames.backend().generation();
        if self.delivered == Some(generation) {
            return;
        }
        match self.frames.backend().composition_content(self.surface) {
            Ok(content) => {
                self.delivered = Some(generation);
                sink(Box::new(CompositionContent(content)) as Box<dyn Any + Send>);
            }
            Err(error) => eprintln!("aqua: composition content unavailable: {error}"),
        }
    }
}

impl FrameTarget for WindowTarget {
    fn paced(&self) -> bool {
        self.frames.paced()
    }

    fn wait_frame(&mut self) {
        self.frames.wait_frame();
    }

    fn diagnostics(&mut self) -> Vec<RenderDiagnostic> {
        self.frames.diagnostics()
    }

    fn present(&mut self, side: &mut RenderSide, frame: FrameId) -> Vec<Feedback> {
        if self.stats.inject_loss.swap(false, Ordering::AcqRel)
            && let Some(driver) = self.frames.backend().driver()
        {
            driver.inject_removal();
        }
        if !self.announced {
            startup_mark("frame_present_begin");
        }
        let feedback = self.frames.present(side, frame);
        let presented = feedback
            .iter()
            .any(|item| matches!(item, Feedback::Presented(_)));
        if presented && !self.composed() && self.viewport != side.viewport() {
            self.viewport = side.viewport();
            self.settle_at = Some(WallInstant::now() + Duration::from_millis(500));
        }
        if presented && crate::mem_probe::memory_report_enabled() {
            static PRESENTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let count = PRESENTS.fetch_add(1, Ordering::Relaxed) + 1;
            if matches!(count, 1..=8 | 60 | 400) {
                startup_mark(&format!("present_{count}"));
            }
        }
        if presented && !self.announced {
            self.announced = true;
            if crate::profile::enabled() {
                startup_mark("first_present");
                flush_startup_lines();
            }
        }
        if let Some(driver) = self.frames.backend().driver() {
            if presented {
                driver.finish_startup();
            }
            driver.profile_backend();
            self.stats
                .device_sharers
                .store(driver.sharers() as u64, Ordering::Relaxed);
        }
        self.deliver_composition();
        feedback
    }

    fn invalidate(&mut self) {
        self.frames.invalidate();
    }

    fn startup_pending(&self) -> bool {
        self.frames
            .backend()
            .driver()
            .is_some_and(WindowHandle::startup_pending)
    }

    fn startup_step(&mut self) {
        if let Some(driver) = self.frames.backend().driver() {
            driver.startup_step();
        }
    }

    fn trim_in(&mut self) -> Option<Duration> {
        self.frames.trim_in()
    }

    fn trim(&mut self) -> Vec<Feedback> {
        self.frames.trim()
    }

    fn maintenance_in(&mut self) -> Option<Duration> {
        let now = WallInstant::now();
        let settle = self.settle_at.map(|at| at.saturating_duration_since(now));
        let trim = self
            .startup_trim_at
            .map(|at| at.saturating_duration_since(now));
        [settle, trim, self.frames.maintenance_in()]
            .into_iter()
            .flatten()
            .min()
    }

    fn maintenance(&mut self) -> bool {
        let now = WallInstant::now();
        if self.startup_trim_at.is_some_and(|at| at <= now) {
            self.startup_trim_at = None;
            if let Some(driver) = self.frames.backend_mut().driver_mut() {
                driver.trim_driver();
            }
        }
        if self.settle_at.is_some_and(|at| at <= now) {
            self.settle_at = None;
            return self.frames.backend_mut().settle_surface(self.surface);
        }
        self.frames.maintenance()
    }

    fn animation_interval(&self, fallback: Duration) -> Duration {
        self.frames.animation_interval(fallback)
    }

    fn visibility(&mut self, hidden: bool) {
        self.frames.visibility(hidden);
    }

    fn repaint(&self) -> Repaint {
        self.frames.repaint()
    }
}

#[cfg(not(target_os = "linux"))]
impl Drop for WindowTarget {
    fn drop(&mut self) {
        let surface = self.surface;
        let _ = self.frames.backend_mut().destroy_surface(surface);
    }
}

struct Wiring {
    #[cfg(windows)]
    hwnd: isize,
    signal: RecoverySignal,
    damage: DamageSlot,
    fonts: SharedFonts,
    runs: SharedRuns,
    clear: Oklch,
}

fn window_frames(
    wiring: Wiring,
    handle: WindowDevice,
    surface: SurfaceId,
    extent: Extent,
    externals: std::sync::mpsc::Receiver<crate::render::link::ExternalUpdate>,
    stats: Arc<RenderStats>,
) -> GpuFrames<WindowDevice> {
    let Wiring {
        #[cfg(windows)]
        hwnd,
        signal,
        damage,
        fonts,
        runs,
        clear,
    } = wiring;
    let lowering = Lowering::new(fonts.clone(), runs.clone())
        .with_clear(clear)
        .with_recovery(signal);
    #[cfg(windows)]
    let lowering = lowering.with_text_window(hwnd);
    GpuFrames::new(handle, surface, extent, lowering, externals, stats)
        .with_hint(PresentHint::Vsync)
        .with_damage_if(damage, runs, |backend| backend.incremental_present())
        .with_repaint_probe(|backend, surface, damage| backend.repaint_bounds(surface, damage))
        .with_owed_frames(|backend, surface| backend.owed_frame_in(surface))
        .with_idle_release(WindowDevice::release_idle)
        .with_pressure(|backend| backend.service_budget())
        .with_visibility(|backend, hidden| backend.set_hidden(hidden))
        .with_memory_plot(|backend| {
            if let Some(driver) = backend.driver() {
                driver.plot_memory();
            }
        })
        .with_maintenance(move |backend| {
            if let Some(driver) = backend.driver_mut() {
                driver.trim_driver();
                driver.save_pipelines();
                driver.report_memory();
            }
            let changed = fonts.lock().fallback_index_snapshot();
            FALLBACK_INDEX.with_borrow_mut(|writer| writer.save(changed));
        })
}

fn plot_all(parts: &[(&str, u64)]) {
    for (name, bytes) in parts {
        crate::profile::plot_bytes(name, *bytes);
    }
}

#[cfg(windows)]
pub fn factory(
    window: WindowId,
    hwnd: isize,
    extent: Extent,
    fonts: SharedFonts,
    runs: SharedRuns,
    clear: Oklch,
) -> InitFactory {
    Box::new(move |context: RenderContext| {
        let RenderContext {
            externals,
            stats,
            composition,
            ..
        } = context;
        Box::new(move || {
            let hub = shared_hub(&fonts)?;
            let signal = RecoverySignal::default();
            let damage: DamageSlot = Rc::default();
            let listener = signal.listener();
            let mut handle = WindowHandle::join(hub.clone(), listener, damage.clone())?;
            let transparent = clear.alpha < 1.0;
            let surface = match transparent {
                true => hub
                    .backend
                    .borrow_mut()
                    .create_composition_surface(window, extent),
                false => handle.create_surface(SurfaceTarget::Native(NativeSurface {
                    window,
                    hwnd: hwnd as u64,
                    extent,
                })),
            }
            .map_err(|e| e.to_string())?;
            if crate::debug::panel() {
                crate::debug::watch(stats.clone(), hwnd);
                crate::debug::window::open(fonts.clone(), runs.clone());
            }
            let shared_stats = stats.clone();
            let wiring = Wiring {
                hwnd,
                signal,
                damage,
                fonts,
                runs,
                clear,
            };
            let frames = window_frames(wiring, handle, surface, extent, externals, stats);
            let frames = match transparent {
                true => frames,
                false => frames.with_layers(compositor_layers(hwnd, window)),
            };
            let mut target = WindowTarget {
                stats: shared_stats,
                frames,
                surface,
                composition: transparent.then_some(composition),
                delivered: None,
                announced: false,
                viewport: None,
                settle_at: None,
                startup_trim_at: Some(WallInstant::now() + Duration::from_millis(500)),
            };
            target.deliver_composition();
            Ok(Box::new(target) as Box<dyn FrameTarget>)
        })
    })
}

#[cfg(target_os = "linux")]
pub fn factory(
    window: WindowId,
    lease: aqua_shell_wayland::SurfaceLease,
    extent: Extent,
    fonts: SharedFonts,
    runs: SharedRuns,
    clear: Oklch,
) -> InitFactory {
    Box::new(move |context: RenderContext| {
        let RenderContext {
            externals, stats, ..
        } = context;
        Box::new(move || {
            TEXT_SERVICES.call_once(|| {
                persist::start_text_services(&fonts);
            });
            let wiring = Wiring {
                signal: RecoverySignal::default(),
                damage: Rc::default(),
                fonts,
                runs,
                clear,
            };
            let handle = WindowDevice::new(window, lease, extent, &wiring)?;
            let surface = SurfaceId(0);
            startup_mark("surface_created");
            if crate::debug::panel() {
                crate::debug::watch(stats.clone(), window.raw() as isize);
            }
            let shared_stats = stats.clone();
            let frames = window_frames(wiring, handle, surface, extent, externals, stats);
            let target = WindowTarget {
                stats: shared_stats,
                frames,
                surface,
                announced: false,
                viewport: None,
                settle_at: None,
                startup_trim_at: Some(WallInstant::now() + Duration::from_millis(500)),
            };
            Ok(Box::new(target) as Box<dyn FrameTarget>)
        })
    })
}

#[cfg(windows)]
#[must_use]
pub(crate) fn refresh_of(hwnd: isize) -> Option<u64> {
    let interval = gpu::window::timing::monitor_interval(gpu::window::timing::monitor_of(hwnd));
    u64::try_from(interval.as_nanos())
        .ok()
        .filter(|nanos| *nanos > 0)
}

#[cfg(target_vendor = "apple")]
pub fn factory(
    window: WindowId,
    lease: crate::native::platform::shell::LayerLease,
    extent: Extent,
    fonts: SharedFonts,
    runs: SharedRuns,
    clear: Oklch,
) -> InitFactory {
    use gpu::window::{Alpha, LayerTarget};
    Box::new(move |context: RenderContext| {
        let RenderContext {
            externals,
            stats,
            render,
            ..
        } = context;
        Box::new(move || {
            let hub = shared_hub(&fonts)?;
            let signal = RecoverySignal::default();
            let damage: DamageSlot = Rc::default();
            let listener = signal.listener();
            let handle = WindowHandle::join(hub.clone(), listener, damage.clone())?;
            let alpha = match clear.alpha < 1.0 {
                true => Alpha::Premultiplied,
                false => Alpha::Opaque,
            };
            let target = LayerTarget {
                window,
                layer: lease.layer(),
                extent,
            };
            let overlay_lease = lease.clone();
            let surface = hub
                .backend
                .borrow_mut()
                .create_layer_surface(
                    target,
                    alpha,
                    Box::new(super::pacer_apple::LayerPacer(lease)),
                )
                .map_err(|e| e.to_string())?;
            hub.backend
                .borrow_mut()
                .wake_when_presented(surface, render)
                .map_err(|e| e.to_string())?;
            startup_mark("surface_created");
            if crate::debug::panel() {
                crate::debug::watch(stats.clone(), window.raw() as isize);
            }
            let shared_stats = stats.clone();
            let wiring = Wiring {
                signal,
                damage,
                fonts,
                runs,
                clear,
            };
            let frames = window_frames(wiring, handle, surface, extent, externals, stats)
                .with_layers(compositor_layers(overlay_lease));
            let target = WindowTarget {
                stats: shared_stats,
                frames,
                surface,
                announced: false,
                viewport: None,
                settle_at: None,
                startup_trim_at: Some(WallInstant::now() + Duration::from_millis(500)),
            };
            Ok(Box::new(target) as Box<dyn FrameTarget>)
        })
    })
}
