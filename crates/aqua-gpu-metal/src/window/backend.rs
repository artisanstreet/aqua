use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aqua_core::geometry::Rect;
use aqua_graph::{Extent, FramePlan};
use aqua_protocol::{
    DeviceStatus, FrameInputs, FrameReport, GpuBackend, GpuCapabilities, GpuError, GpuReadback,
    PresentHint, PresentTimes, RecoveryReport, SurfaceId, SurfacePixels, SurfaceTarget,
    UploadBatch, WindowId,
};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_metal::{MTLCommandBuffer, MTLTextureUsage};
use objc2_quartz_core::CAMetalLayer;

use super::layer::{Alpha, Drawable, Layer, PresentedWake};
use super::pacing::{
    presentation, FrameSlot, InFlight, PaceReport, Pacer, Queue, Screen, Slot, SurfacePacer, Wait,
};
use crate::hal::budget::{pressure, trim_for, MemoryBudget, Pressure, Trim, Visibility};
use crate::hal::{Device, DeviceOptions, Texture, TextureDesc};
use crate::ledger::Kind as LedgerKind;
use crate::scene::{
    capabilities, staging_bytes, Error as SceneError, Frames, PassTiming, PersistentStats,
    PersistentTextures, PipelineKind, PipelineStats, RuntimeCompiler, SceneOptions, SceneRenderer,
    ShaderCompiler, SurfaceFormat, Warmup,
};
use crate::window::damage::{damage_bounds, repaint_region, PixelRect};

const PRESENT_LABEL: &str = "aqua present";

#[derive(Clone, Debug, PartialEq)]
pub struct WindowOptions {
    pub device: DeviceOptions,
    pub scene: SceneOptions,
    pub compiler: ShaderCompiler,
    pub readable_surface: bool,
}

impl Default for WindowOptions {
    fn default() -> Self {
        Self {
            device: DeviceOptions::default(),
            scene: SceneOptions::default(),
            compiler: ShaderCompiler::default(),
            readable_surface: true,
        }
    }
}

impl WindowOptions {
    pub fn from_env() -> Self {
        Self {
            device: DeviceOptions::from_env(),
            scene: SceneOptions::default(),
            compiler: ShaderCompiler::from_env(),
            readable_surface: true,
        }
    }
}

pub struct LayerTarget {
    pub window: WindowId,
    pub layer: Retained<CAMetalLayer>,
    pub extent: Extent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureRecovery {
    HostMustReupload,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoveryNotice {
    pub generation: u32,
    pub software: bool,
    pub textures: TextureRecovery,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowStats {
    pub frames: u64,
    pub presents: u64,
    pub unavailable: u64,
    pub recoveries: u32,
    pub last_repaint_area: i64,
    pub scissored_frames: u64,
    pub skipped_pixels: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PhaseTimes {
    pub validate: Duration,
    pub slot_wait: Duration,
    pub acquire: Duration,
    pub record: Duration,
    pub present: Duration,
    pub resize: Duration,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryBreakdown {
    pub drawable_bytes: u64,
    pub canvas_bytes: u64,
    pub transient_heap_bytes: u64,
    pub frame_upload_bytes: u64,
    pub atlas_resident_bytes: u64,
    pub local_usage: u64,
    pub local_budget: u64,
}

impl MemoryBreakdown {
    pub fn attributed(&self) -> u64 {
        self.drawable_bytes
            + self.canvas_bytes
            + self.transient_heap_bytes
            + self.frame_upload_bytes
            + self.atlas_resident_bytes
    }

    pub fn unattributed(&self) -> u64 {
        self.local_usage.saturating_sub(self.attributed())
    }
}

enum FrameState {
    Idle,
    Acquired(Drawable),
    Rendered {
        drawable: Drawable,
        command: Option<(usize, Retained<ProtocolObject<dyn MTLCommandBuffer>>)>,
    },
    Unavailable(Screen),
}

enum Canvas {
    Absent,
    Blank(Texture),
    Painted(Texture),
}

impl Canvas {
    fn painted_at(&self, extent: Extent) -> bool {
        matches!(self, Canvas::Painted(texture) if texture.extent() == extent)
    }

    fn bytes(&self) -> u64 {
        match self {
            Canvas::Absent => 0,
            Canvas::Blank(texture) | Canvas::Painted(texture) => texture.extent().texels() * 4,
        }
    }

    fn forget(&mut self) {
        *self = match std::mem::replace(self, Canvas::Absent) {
            Canvas::Painted(texture) | Canvas::Blank(texture) => Canvas::Blank(texture),
            Canvas::Absent => Canvas::Absent,
        };
    }

    fn take(&mut self, device: &Device, extent: Extent) -> Result<(Texture, bool), GpuError> {
        match std::mem::replace(self, Canvas::Absent) {
            Canvas::Painted(texture) if texture.extent() == extent => Ok((texture, true)),
            Canvas::Blank(texture) if texture.extent() == extent => Ok((texture, false)),
            Canvas::Absent | Canvas::Blank(_) | Canvas::Painted(_) => Texture::new(
                device,
                TextureDesc {
                    extent,
                    format: super::layer::FORMAT,
                    usage: MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead,
                    label: "window_canvas",
                    kind: LedgerKind::Swapchain,
                    bytes: extent.texels() * 4,
                },
            )
            .map(|texture| (texture, false))
            .map_err(device_error),
        }
    }
}

struct WindowSurface {
    window: WindowId,
    layer: Layer,
    canvas: Canvas,
    frame: FrameState,
    slot: FrameSlot,
    pacing: Pacer,
    pacer: Box<dyn SurfacePacer>,
}

struct Gpu {
    device: Arc<Device>,
    renderer: SceneRenderer,
    textures: PersistentTextures,
    frames: Frames,
}

enum Startup {
    BeforeFirstFrame,
    Warming(VecDeque<PipelineKind>),
}

struct Handoff(Result<WindowBackend, GpuError>);

unsafe impl Send for Handoff {}

type Early = std::thread::JoinHandle<Handoff>;

fn early() -> std::sync::MutexGuard<'static, Option<Early>> {
    static EARLY: std::sync::Mutex<Option<Early>> = std::sync::Mutex::new(None);
    EARLY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub struct WindowBackend {
    startup: Startup,
    surfaces: HashMap<SurfaceId, WindowSurface>,
    gpu: Gpu,
    options: WindowOptions,
    compiler: RuntimeCompiler,
    capabilities: GpuCapabilities,
    pending: Vec<UploadBatch>,
    next_surface: u32,
    generation: u32,
    retired_revisions: u64,
    visibility: Visibility,
    stats: WindowStats,
    phases: PhaseTimes,
    listener: Option<Box<dyn FnMut(RecoveryNotice)>>,
}

fn device_error(error: crate::hal::Error) -> GpuError {
    SceneError::from(error).into()
}

fn describe(device: &Device, custom_passes: bool) -> GpuCapabilities {
    let mut described = capabilities(device.info(), custom_passes);
    described.features.window_surfaces = true;
    described
}

fn whole(extent: Extent) -> Rect {
    Rect {
        x: 0.0,
        y: 0.0,
        w: extent.width as f32,
        h: extent.height as f32,
    }
}

impl Gpu {
    fn new(
        options: &WindowOptions,
        cache: Option<&[u8]>,
        compiler: &RuntimeCompiler,
        warmup: Warmup,
    ) -> Result<Self, GpuError> {
        let device = Device::create(&options.device).map_err(device_error)?;
        let mut renderer = SceneRenderer::new(&device, cache, options.scene, compiler.clone())?;
        renderer.warm(
            super::layer::FORMAT,
            &[PipelineKind::Copy, PipelineKind::Clear],
            warmup,
        )?;
        Ok(Self {
            textures: PersistentTextures::new(&device),
            frames: Frames::new(&device, options.scene.timestamps),
            renderer,
            device,
        })
    }
}

impl WindowSurface {
    fn interval(&self) -> Duration {
        self.pacing.interval(self.pacer.refresh())
    }

    fn observe_presentations(&mut self) {
        let pacer = &*self.pacer;
        self.layer
            .feedback()
            .take_shown()
            .into_iter()
            .for_each(|shown| self.pacing.observe(presentation(shown, pacer)));
    }

    fn poll(&mut self) {
        let interval = self.interval();
        let outcome = self.layer.feedback().wait(Duration::ZERO);
        self.slot.resolve(Instant::now(), outcome, interval);
        self.observe_presentations();
    }

    fn in_flight(&self) -> InFlight {
        self.layer.feedback().in_flight(self.layer.extent())
    }

    fn drawable_free(&self) -> bool {
        self.layer.feedback().queue() == Queue::Room
            || (self.slot.slot() == Slot::Starved && !self.pacer.covered())
    }

    fn acquire(&mut self) {
        if !matches!(self.frame, FrameState::Idle) {
            return;
        }
        self.frame = match self.drawable_free() {
            true => match self.layer.next_drawable() {
                Some(drawable) => FrameState::Acquired(drawable),
                None => FrameState::Unavailable(Screen::Unsettled {
                    since: Instant::now(),
                }),
            },
            false => FrameState::Unavailable(Screen::Behind),
        };
    }

    fn settle(&mut self) {
        self.frame = FrameState::Idle;
    }
}

impl WindowBackend {
    pub fn new(options: WindowOptions) -> Result<Self, GpuError> {
        Self::with_pipeline_cache(options, None)
    }

    pub fn with_pipeline_cache(
        options: WindowOptions,
        cache: Option<&[u8]>,
    ) -> Result<Self, GpuError> {
        Self::start(options, cache, Warmup::Hinted)
    }

    pub fn begin_early(
        options: WindowOptions,
        cache: impl FnOnce() -> Option<Vec<u8>> + Send + 'static,
    ) {
        let mut slot = early();
        if slot.is_none() {
            *slot = Some(std::thread::spawn(move || {
                objc2::rc::autoreleasepool(|_| {
                    Handoff(Self::start(options, cache().as_deref(), Warmup::FirstFrame))
                })
            }));
        }
    }

    pub fn take_early() -> Option<Result<Self, GpuError>> {
        let started = early().take()?;
        let Handoff(outcome) = started
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        Some(outcome)
    }

    fn start(
        options: WindowOptions,
        cache: Option<&[u8]>,
        warmup: Warmup,
    ) -> Result<Self, GpuError> {
        let compiler = RuntimeCompiler::load(&options.compiler);
        let gpu = Gpu::new(&options, cache, &compiler, warmup)?;
        Ok(Self {
            startup: match warmup {
                Warmup::FirstFrame => Startup::BeforeFirstFrame,
                Warmup::Hinted => Startup::Warming(VecDeque::new()),
            },
            capabilities: describe(&gpu.device, gpu.renderer.custom_passes()),
            surfaces: HashMap::new(),
            gpu,
            options,
            compiler,
            pending: Vec::new(),
            next_surface: 0,
            generation: 0,
            retired_revisions: 0,
            visibility: Visibility::Visible,
            stats: WindowStats::default(),
            phases: PhaseTimes::default(),
            listener: None,
        })
    }

    pub fn create_layer_surface(
        &mut self,
        target: LayerTarget,
        alpha: Alpha,
        pacer: Box<dyn SurfacePacer>,
    ) -> Result<SurfaceId, GpuError> {
        let LayerTarget {
            window,
            layer,
            extent,
        } = target;
        if extent.width == 0 || extent.height == 0 {
            return Err(GpuError::DeviceFailure(format!(
                "window {} has an empty {}x{} layer",
                window.raw(),
                extent.width,
                extent.height
            )));
        }
        let id = SurfaceId(self.next_surface);
        self.next_surface += 1;
        self.surfaces.insert(
            id,
            WindowSurface {
                window,
                layer: Layer::new(
                    layer,
                    &self.gpu.device.raw,
                    extent,
                    alpha,
                    !self.options.readable_surface,
                ),
                canvas: Canvas::Absent,
                frame: FrameState::Idle,
                slot: FrameSlot::default(),
                pacing: Pacer::default(),
                pacer,
            },
        );
        Ok(id)
    }

    pub fn owed_frame_in(&self, surface: SurfaceId) -> Result<Option<Duration>, GpuError> {
        let entry = self
            .surfaces
            .get(&surface)
            .ok_or(GpuError::UnknownSurface(surface))?;
        Ok(entry.slot.owed_frame_in(
            entry.layer.feedback().screen(),
            entry.layer.feedback().queue(),
            entry.pacer.covered(),
            Instant::now(),
            entry.interval(),
        ))
    }

    pub fn wake_when_presented(
        &mut self,
        surface: SurfaceId,
        wake: PresentedWake,
    ) -> Result<(), GpuError> {
        let entry = self
            .surfaces
            .get(&surface)
            .ok_or(GpuError::UnknownSurface(surface))?;
        assert!(
            entry.layer.feedback().wake_with(wake),
            "invariant: surface {} gets one presentation wake",
            surface.0
        );
        Ok(())
    }

    pub fn set_recovery_listener(&mut self, listener: Box<dyn FnMut(RecoveryNotice)>) {
        self.listener = Some(listener);
    }

    pub fn finish_startup(&mut self) {
        self.gpu.renderer.close_startup();
        if matches!(self.startup, Startup::BeforeFirstFrame) {
            let deferred = self.gpu.renderer.deferred_pipelines(super::layer::FORMAT);
            self.startup = Startup::Warming(deferred.into());
        }
    }

    pub fn startup_pending(&self) -> bool {
        matches!(&self.startup, Startup::Warming(kinds) if !kinds.is_empty())
    }

    pub fn startup_step(&mut self) -> Result<(), GpuError> {
        let Startup::Warming(kinds) = &mut self.startup else {
            return Ok(());
        };
        let Some(kind) = kinds.pop_front() else {
            return Ok(());
        };
        if let Err(error) = self.gpu.renderer.warm_one(kind, super::layer::FORMAT) {
            kinds.clear();
            return Err(error.into());
        }
        if kinds.is_empty() {
            self.gpu.renderer.refresh_archive();
        }
        Ok(())
    }

    pub fn generation(&self) -> u32 {
        self.generation
    }

    pub fn device_status(&self) -> DeviceStatus {
        match self.gpu.device.is_lost() {
            true => DeviceStatus::Lost,
            false => DeviceStatus::Healthy,
        }
    }

    pub fn inject_device_removal(&self) {
        self.gpu.device.inject_loss();
    }

    pub fn validating(&self) -> bool {
        self.gpu.device.validating()
    }

    pub fn metal_object_classes(&self) -> String {
        self.gpu.device.object_classes()
    }

    pub fn validation_errors(&self) -> Vec<String> {
        self.gpu.device.validation_errors()
    }

    pub fn incremental_present(&self) -> bool {
        true
    }

    pub fn stats(&self) -> WindowStats {
        self.stats
    }

    pub fn phases(&self) -> PhaseTimes {
        self.phases
    }

    pub fn ledger(&self) -> crate::ledger::Snapshot {
        crate::ledger::snapshot()
    }

    pub fn gpu_frame_time(&self) -> Option<Duration> {
        self.gpu.frames.gpu_time()
    }

    pub fn gpu_pass_timing(&self) -> &PassTiming {
        self.gpu.frames.pass_timing()
    }

    pub fn pipeline_stats(&self) -> PipelineStats {
        self.gpu.renderer.pipeline_stats()
    }

    pub fn late_pipelines(&self) -> Vec<String> {
        self.gpu
            .renderer
            .late_pipelines()
            .iter()
            .map(|kind| format!("{kind:?}"))
            .collect()
    }

    pub fn pipeline_revision(&mut self) -> u64 {
        self.gpu.renderer.refresh_archive();
        self.retired_revisions + self.gpu.renderer.pipeline_revision()
    }

    pub fn pipeline_cache(&self) -> Option<Vec<u8>> {
        Some(self.gpu.renderer.pipeline_cache())
    }

    pub fn persistent_stats(&self) -> PersistentStats {
        self.gpu.textures.stats()
    }

    pub fn memory_budget(&self) -> Option<MemoryBudget> {
        Some(self.gpu.device.memory_budget())
    }

    pub fn memory_breakdown(&self) -> MemoryBreakdown {
        let textures = self.gpu.textures.stats();
        let local = self.gpu.device.memory_budget();
        MemoryBreakdown {
            drawable_bytes: self
                .surfaces
                .values()
                .map(|entry| entry.layer.bytes())
                .sum(),
            canvas_bytes: self
                .surfaces
                .values()
                .map(|entry| entry.canvas.bytes())
                .sum(),
            transient_heap_bytes: self.gpu.renderer.transient_bytes(),
            frame_upload_bytes: self.gpu.frames.ring_bytes(),
            atlas_resident_bytes: textures.resident_bytes + textures.pooled_bytes,
            local_usage: local.usage,
            local_budget: local.budget,
        }
    }

    pub fn trim(&mut self, trim: Trim) -> u64 {
        let gpu = &mut self.gpu;
        let mut freed = gpu.renderer.trim(&trim);
        if trim.shrink_upload_ring {
            freed += gpu.frames.ring_bytes();
            gpu.frames.shrink();
        }
        if trim.evict_idle_resources {
            freed += gpu.textures.drain_pool();
        }
        if trim.free_transients {
            for entry in self.surfaces.values_mut() {
                freed += entry.canvas.bytes();
                entry.canvas = Canvas::Absent;
            }
        }
        freed
    }

    pub fn set_visibility(&mut self, visibility: Visibility) -> Trim {
        self.visibility = visibility;
        if visibility == Visibility::Hidden {
            for entry in self.surfaces.values_mut() {
                entry.frame = FrameState::Idle;
                entry.canvas = Canvas::Absent;
                entry.layer.release_drawables();
            }
        }
        let trim = trim_for(self.pressure(), visibility);
        self.trim(trim);
        trim
    }

    pub fn service_budget(&mut self) -> u64 {
        let trim = trim_for(self.pressure(), self.visibility);
        self.trim(trim)
    }

    fn pressure(&self) -> Pressure {
        pressure(self.gpu.device.memory_budget())
    }

    pub fn surface_extent(&self, surface: SurfaceId) -> Option<Extent> {
        self.surfaces
            .get(&surface)
            .map(|entry| entry.layer.extent())
    }

    pub fn surface_window(&self, surface: SurfaceId) -> Option<WindowId> {
        self.surfaces.get(&surface).map(|entry| entry.window)
    }

    pub fn surface_alpha(&self, surface: SurfaceId) -> Option<Alpha> {
        self.surfaces.get(&surface).map(|entry| entry.layer.alpha())
    }

    pub fn frame_slot(&self, surface: SurfaceId) -> Option<Slot> {
        self.surfaces.get(&surface).map(|entry| entry.slot.slot())
    }

    pub fn pacing(&mut self, surface: SurfaceId) -> Option<PaceReport> {
        let entry = self.surfaces.get_mut(&surface)?;
        entry.poll();
        Some(entry.pacing.report())
    }

    pub fn refresh_interval(&self, surface: SurfaceId) -> Option<Duration> {
        self.surfaces.get(&surface).map(WindowSurface::interval)
    }

    pub fn repaint_bounds(&self, surface: SurfaceId, damage: &[Rect]) -> Option<Rect> {
        let entry = self.surfaces.get(&surface)?;
        let extent = entry.layer.extent();
        match entry.canvas.painted_at(extent) {
            true => damage_bounds(damage, extent).map(PixelRect::to_rect),
            false => Some(whole(extent)),
        }
    }

    pub fn execute_damaged(
        &mut self,
        plan: &FramePlan,
        inputs: &FrameInputs,
        damage: &[Rect],
    ) -> Result<FrameReport, GpuError> {
        self.execute_frame(plan, inputs.surface, Some(damage))
    }

    fn execute_frame(
        &mut self,
        plan: &FramePlan,
        surface: SurfaceId,
        damage: Option<&[Rect]>,
    ) -> Result<FrameReport, GpuError> {
        let started = Instant::now();
        if self.gpu.device.validating() || cfg!(debug_assertions) {
            aqua_graph::validate(plan)?;
        }
        let validated = started.elapsed();
        let entry = self
            .surfaces
            .get_mut(&surface)
            .ok_or(GpuError::UnknownSurface(surface))?;
        let extent = entry.layer.extent();
        if plan.extent != extent {
            return Err(GpuError::ExtentMismatch {
                plan: plan.extent,
                surface: extent,
            });
        }
        entry
            .layer
            .set_framebuffer_only(!self.options.readable_surface);
        let gpu = &mut self.gpu;
        gpu.device.check("frame execute").map_err(device_error)?;
        let record_started = Instant::now();
        let ring = gpu.renderer.prepare(plan) + staging_bytes(&self.pending);
        let mut frame = gpu.frames.begin(ring).map_err(device_error)?;
        let pending = std::mem::take(&mut self.pending);
        let uploaded = gpu.textures.apply(&mut frame, &pending);
        let upload_bytes = gpu.renderer.pack(&mut frame, plan);
        let acquire_started = Instant::now();
        entry.acquire();
        let acquired_in = acquire_started.elapsed();
        let drawable = match std::mem::replace(&mut entry.frame, FrameState::Idle) {
            FrameState::Acquired(drawable) | FrameState::Rendered { drawable, .. } => drawable,
            FrameState::Unavailable(screen) => {
                entry.frame = FrameState::Unavailable(screen);
                entry.canvas.forget();
                frame.submit();
                uploaded?;
                self.stats.unavailable += 1;
                return Ok(FrameReport {
                    passes: 0,
                    instances: 0,
                    cpu_time: started.elapsed(),
                    device: DeviceStatus::Healthy,
                    barriers: 0,
                    transient_bytes: gpu.renderer.transient_bytes(),
                    gpu_time: gpu.frames.gpu_time(),
                });
            }
            FrameState::Idle => unreachable!("acquire leaves a surface with a drawable or none"),
        };
        let (canvas, painted) = match entry.canvas.take(&gpu.device, extent) {
            Ok(canvas) => canvas,
            Err(error) => {
                frame.submit();
                entry.frame = FrameState::Acquired(drawable);
                return Err(error);
            }
        };
        let repaint = match (damage, painted) {
            (Some(rects), true) => repaint_region(plan, rects),
            (Some(_), false) | (None, _) => None,
        };
        let recorded = uploaded
            .and_then(|_| {
                gpu.renderer.record_packed(
                    &mut frame,
                    plan,
                    canvas.view(),
                    &gpu.textures,
                    upload_bytes,
                    repaint,
                )
            })
            .and_then(|stats| {
                gpu.renderer
                    .present_canvas(&mut frame, canvas.view(), drawable.view())
                    .map(|()| stats)
            });
        let (slot, command) = frame.finish();
        match recorded {
            Ok(stats) => {
                entry.canvas = Canvas::Painted(canvas);
                entry.frame = FrameState::Rendered {
                    drawable,
                    command: Some((slot, command)),
                };
                self.phases = PhaseTimes {
                    validate: validated,
                    acquire: acquired_in,
                    record: record_started.elapsed(),
                    ..self.phases
                };
                self.stats.frames += 1;
                let total = extent.texels();
                let area = repaint.map_or(total, PixelRect::area);
                if repaint.is_some() {
                    self.stats.scissored_frames += 1;
                }
                self.stats.skipped_pixels += total - area;
                self.stats.last_repaint_area = area as i64;
                Ok(FrameReport {
                    passes: stats.passes,
                    instances: stats.instances,
                    cpu_time: started.elapsed(),
                    device: DeviceStatus::Healthy,
                    barriers: 0,
                    transient_bytes: gpu.renderer.transient_bytes(),
                    gpu_time: gpu.frames.gpu_time(),
                })
            }
            Err(error) => {
                entry.canvas = Canvas::Blank(canvas);
                command.commit();
                gpu.frames.track(slot, command);
                entry.frame = FrameState::Rendered {
                    drawable,
                    command: None,
                };
                Err(error.into())
            }
        }
    }

    fn present_frame(&mut self, surface: SurfaceId) -> Result<PresentTimes, GpuError> {
        let started = Instant::now();
        self.gpu.device.check("present").map_err(device_error)?;
        let entry = self
            .surfaces
            .get_mut(&surface)
            .ok_or(GpuError::UnknownSurface(surface))?;
        match std::mem::replace(&mut entry.frame, FrameState::Idle) {
            FrameState::Rendered { drawable, command } => {
                let in_flight = entry.in_flight();
                let min_duration = entry.interval().as_secs_f64() * 0.25;
                match command {
                    Some((slot, command)) => {
                        entry.layer.present(&drawable, &command, min_duration);
                        command.commit();
                        self.gpu.frames.track(slot, command);
                    }
                    None => {
                        let command = self
                            .gpu
                            .device
                            .command_buffer(PRESENT_LABEL)
                            .map_err(device_error)?;
                        entry.layer.present(&drawable, &command, min_duration);
                        command.commit();
                    }
                }
                let now = Instant::now();
                entry
                    .layer
                    .feedback()
                    .set_screen(in_flight.screen_after_present(now));
                entry.slot.presented(now);
                self.stats.presents += 1;
                self.phases.present = started.elapsed();
            }
            FrameState::Unavailable(screen) => entry.layer.feedback().set_screen(screen),
            unexecuted @ (FrameState::Idle | FrameState::Acquired(_)) => {
                entry.frame = unexecuted;
                return Err(GpuError::DeviceFailure(
                    "surface has no executed frame".into(),
                ));
            }
        }
        Ok(PresentTimes {
            queued: started.elapsed(),
        })
    }

    fn recover_device(&mut self) -> Result<RecoveryReport, GpuError> {
        let cache = self.gpu.renderer.pipeline_cache();
        let gpu = Gpu::new(&self.options, Some(&cache), &self.compiler, Warmup::Hinted)?;
        self.pending.clear();
        self.surfaces.values_mut().for_each(|entry| {
            entry.settle();
            entry.canvas = Canvas::Absent;
            entry.layer.attach(&gpu.device.raw);
            entry.pacing.restart();
        });
        let count = self.surfaces.len() as u32;
        self.capabilities = describe(&gpu.device, gpu.renderer.custom_passes());
        self.retired_revisions += self.gpu.renderer.pipeline_revision();
        self.gpu = gpu;
        self.generation += 1;
        self.stats.recoveries += 1;
        let notice = RecoveryNotice {
            generation: self.generation,
            software: false,
            textures: TextureRecovery::HostMustReupload,
        };
        if let Some(listener) = self.listener.as_mut() {
            listener(notice);
        }
        Ok(RecoveryReport {
            rebuilt_surfaces: count,
        })
    }

    fn read_drawable(&mut self, surface: SurfaceId) -> Result<SurfacePixels, GpuError> {
        let entry = self
            .surfaces
            .get_mut(&surface)
            .ok_or(GpuError::UnknownSurface(surface))?;
        let FrameState::Rendered { drawable, command } = &mut entry.frame else {
            return Err(GpuError::DeviceFailure(
                "surface has no unpresented frame".into(),
            ));
        };
        if let Some((slot, cmd)) = command.take() {
            cmd.commit();
            self.gpu.frames.track(slot, cmd);
            self.gpu.frames.settle_slot(slot).map_err(device_error)?;
        }
        let extent = drawable.extent();
        let format = SurfaceFormat::Bgra8Unorm;
        let bytes = self
            .gpu
            .frames
            .read_texture(drawable.view(), format.texel_bytes())
            .map_err(device_error)?;
        Ok(SurfacePixels {
            extent,
            rgba8: format.to_rgba8(&bytes, extent.width as usize, extent.height as usize),
        })
    }
}

impl Drop for WindowBackend {
    fn drop(&mut self) {
        self.surfaces.values_mut().for_each(WindowSurface::settle);
        self.gpu.frames.wait_idle();
    }
}

impl GpuBackend for WindowBackend {
    type Error = GpuError;

    fn capabilities(&self) -> &GpuCapabilities {
        &self.capabilities
    }

    fn create_surface(&mut self, target: SurfaceTarget) -> Result<SurfaceId, GpuError> {
        match target {
            SurfaceTarget::Metal(_) => Err(GpuError::Unsupported(
                "a Metal layer without its pacer: use WindowBackend::create_layer_surface",
            )),
            SurfaceTarget::Native(_) | SurfaceTarget::Window(_) | SurfaceTarget::Wayland(_) => Err(
                GpuError::Unsupported("non-Metal window surfaces on the Metal backend"),
            ),
            SurfaceTarget::Offscreen(_) => Err(GpuError::Unsupported(
                "offscreen surfaces on the window backend",
            )),
        }
    }

    fn upload(&mut self, batch: UploadBatch) -> Result<(), GpuError> {
        if !batch.textures.is_empty() {
            self.gpu.renderer.invalidate_layers(&batch);
            self.pending.push(batch);
        }
        Ok(())
    }

    fn execute(&mut self, plan: &FramePlan, inputs: &FrameInputs) -> Result<FrameReport, GpuError> {
        self.execute_frame(plan, inputs.surface, None)
    }

    fn present(
        &mut self,
        surface: SurfaceId,
        _hint: PresentHint,
    ) -> Result<PresentTimes, GpuError> {
        self.present_frame(surface)
    }

    fn present_with_damage(
        &mut self,
        surface: SurfaceId,
        _hint: PresentHint,
        _damage: &[Rect],
    ) -> Result<PresentTimes, GpuError> {
        self.present_frame(surface)
    }

    fn recover(&mut self) -> Result<RecoveryReport, GpuError> {
        self.recover_device()
    }

    fn resize_surface(&mut self, surface: SurfaceId, extent: Extent) -> Result<(), GpuError> {
        let entry = self
            .surfaces
            .get_mut(&surface)
            .ok_or(GpuError::UnknownSurface(surface))?;
        if entry.layer.extent() == extent {
            return Ok(());
        }
        let started = Instant::now();
        entry.settle();
        entry.canvas = Canvas::Absent;
        entry.layer.resize(extent);
        self.phases.resize = started.elapsed();
        Ok(())
    }

    fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), GpuError> {
        let mut entry = self
            .surfaces
            .remove(&surface)
            .ok_or(GpuError::UnknownSurface(surface))?;
        entry.settle();
        self.gpu.frames.wait_idle();
        Ok(())
    }

    fn wait_for_frame_slot(&mut self, surface: SurfaceId) -> Result<(), GpuError> {
        self.wait_for_frame_slot_with_hint(surface, PresentHint::Vsync)
    }

    fn defer_unavailable_frame(&mut self, surface: SurfaceId) -> bool {
        let Some(entry) = self.surfaces.get_mut(&surface) else {
            return false;
        };
        let FrameState::Unavailable(screen) = entry.frame else {
            return false;
        };
        entry.settle();
        entry.layer.feedback().set_screen(screen);
        self.stats.unavailable += 1;
        true
    }

    fn wait_for_frame_slot_with_hint(
        &mut self,
        surface: SurfaceId,
        hint: PresentHint,
    ) -> Result<(), GpuError> {
        let started = Instant::now();
        let entry = self
            .surfaces
            .get_mut(&surface)
            .ok_or(GpuError::UnknownSurface(surface))?;
        entry.observe_presentations();
        if entry.pacing.has_feedback()
            && entry.pacer.covered()
            && matches!(entry.frame, FrameState::Idle)
        {
            entry.layer.release_drawables();
            entry.frame = FrameState::Unavailable(Screen::Behind);
            self.phases.slot_wait = started.elapsed();
            return Ok(());
        }
        let interval = entry.interval();
        let waited = match entry.slot.plan(Instant::now(), hint, interval) {
            Wait::None => None,
            Wait::Poll => Some(entry.layer.feedback().wait(Duration::ZERO)),
            Wait::For(timeout) => Some(entry.layer.feedback().wait(timeout)),
        };
        if let Some(outcome) = waited {
            entry.slot.resolve(Instant::now(), outcome, interval);
        }
        entry.observe_presentations();
        self.gpu.frames.reap_completed();
        if !entry.drawable_free() && matches!(entry.frame, FrameState::Idle) {
            entry.frame = FrameState::Unavailable(Screen::Behind);
        }
        self.phases.slot_wait = started.elapsed();
        Ok(())
    }
}

impl GpuReadback for WindowBackend {
    fn read_surface(&mut self, surface: SurfaceId) -> Result<SurfacePixels, GpuError> {
        self.read_drawable(surface)
    }
}
