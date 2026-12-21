use std::cell::OnceCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use aqua_core::Rect;
use aqua_gpu_ref::frame::{BgraFrame, Frame};
use aqua_gpu_ref::kernels::Kernels;
use aqua_gpu_ref::raster::to_rgba8;
use aqua_gpu_ref::sprites::Textures;
use aqua_gpu_vulkan::hal::budget::{pressure, BudgetSource, MemoryBudget, Pressure};
use aqua_gpu_vulkan::hal::selection::AdapterPreference;
use aqua_gpu_vulkan::window::damage::{Damage, PixelRect};
use aqua_gpu_vulkan::window::pacing::{FrameSlot, Pacer, SurfacePacer, Wait};
use aqua_gpu_vulkan::window::{Alpha, WindowBackend, WindowOptions};
use aqua_graph::{Extent, FramePlan, TextureFormat};
use aqua_protocol::{
    FeatureTier, Features, FrameInputs, FrameReport, GpuBackend, GpuCapabilities, GpuError,
    PresentHint, PresentTimes, RecoveryReport, SurfaceId, SurfaceTarget, TextureOp, TextureRegion,
    TextureUpload, UploadBatch, WaylandSurface, WindowId,
};
use aqua_shell_wayland::SurfaceLease;
use aqua_text::SharedFonts;

use super::{shared_hub, DamageSlot, Hub, RecoverySignal, WindowHandle, Wiring};
use crate::native::pacer::LeasePacer;

#[cfg(test)]
#[path = "../../../tests/native/gpu/wayland.rs"]
mod tests;

const WINDOW_SURFACE: SurfaceId = SurfaceId(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Preference {
    Automatic,
    Direct,
    Vulkan,
}

fn preference(
    shm: bool,
    renderer: Option<&str>,
    adapter: &AdapterPreference,
    software: Option<&str>,
) -> Preference {
    match (shm, renderer, adapter) {
        (false, _, _) | (_, Some("vulkan"), _) => Preference::Vulkan,
        (_, Some("software"), _) => Preference::Direct,
        (_, _, AdapterPreference::Any) => match software.map(str::to_ascii_lowercase).as_deref() {
            Some("1" | "true" | "yes" | "on") => Preference::Direct,
            _ => Preference::Automatic,
        },
        _ => Preference::Vulkan,
    }
}

fn hardware_hub(options: WindowOptions) -> Result<Option<Rc<Hub>>, String> {
    if let Some(hub) = super::HUB.with(|slot| slot.borrow().upgrade()) {
        let software = hub.backend.borrow().capabilities().features.software;
        return Ok((!software).then_some(hub));
    }
    super::startup_mark("hub_begin");
    let start = Instant::now();
    let cache = super::persist::load_pipeline_cache();
    WindowBackend::when_hardware_available(options, cache.as_deref())
        .map(|backend| backend.map(|backend| super::register_hub(backend, start)))
        .map_err(|error| error.to_string())
}

fn system_memory(meminfo: &str) -> Option<MemoryBudget> {
    let field = |name: &str| {
        meminfo.lines().find_map(|line| {
            let rest = line.strip_prefix(name)?.strip_prefix(':')?;
            let kib = rest.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()?;
            Some(kib * 1024)
        })
    };
    let total = field("MemTotal")?;
    let available = field("MemAvailable")?;
    Some(MemoryBudget {
        budget: total,
        usage: total.saturating_sub(available),
        source: BudgetSource::Driver,
    })
}

fn pixel_regions(rects: &[PixelRect]) -> Vec<[i32; 4]> {
    rects
        .iter()
        .map(|rect| {
            [
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
            ]
        })
        .collect()
}

struct Window {
    id: WindowId,
    lease: Rc<SurfaceLease>,
    extent: Extent,
    alpha: Alpha,
    fonts: SharedFonts,
    recovery: RecoverySignal,
    damage: DamageSlot,
}

impl Window {
    fn open(&self) -> Result<Vulkan, GpuError> {
        let hub = shared_hub(&self.fonts).map_err(GpuError::DeviceFailure)?;
        self.join(hub)
    }

    fn join(&self, hub: Rc<Hub>) -> Result<Vulkan, GpuError> {
        let handle = WindowHandle::join(hub.clone(), self.recovery.listener(), self.damage.clone())
            .map_err(GpuError::DeviceFailure)?;
        let target = WaylandSurface {
            window: self.id,
            display: self.lease.display_handle(),
            surface: self.lease.surface_handle(),
            extent: self.extent,
        };
        let pacer = LeasePacer(self.lease.clone());
        let surface =
            hub.backend
                .borrow_mut()
                .create_wayland_surface(target, self.alpha, Box::new(pacer))?;
        Ok(Vulkan {
            handle,
            surface: Some(surface),
        })
    }
}

enum MemoryProbe {
    Readable,
    Unreadable,
}

enum Gpu {
    Promotable,
    Exhausted,
}

enum Output {
    Packed,
    Reference(Vec<u8>),
}

enum Shown {
    Nothing,
    Frame { extent: Extent, pixels: Vec<u8> },
}

struct Direct {
    gpu: Gpu,
    kernels: OnceCell<Kernels>,
    frame: BgraFrame,
    output: Output,
    shown: Shown,
    presenting: Option<Vec<Rect>>,
    textures: Textures,
    capabilities: GpuCapabilities,
    slot: FrameSlot,
    pacing: Pacer,
    memory: MemoryProbe,
}

impl Direct {
    fn new(gpu: Gpu) -> Self {
        Self {
            gpu,
            kernels: OnceCell::new(),
            frame: BgraFrame::default(),
            output: Output::Packed,
            shown: Shown::Nothing,
            presenting: None,
            textures: Textures::default(),
            capabilities: GpuCapabilities {
                backend: "wayland-shm".into(),
                adapter: "CPU".into(),
                tier: FeatureTier::Baseline,
                max_texture_extent: 16384,
                heap_alignment: aqua_gpu_vulkan::scene::HEAP_ALIGNMENT,
                features: Features {
                    window_surfaces: true,
                    ..Features::REFERENCE
                },
            },
            slot: FrameSlot::default(),
            pacing: Pacer::default(),
            memory: MemoryProbe::Readable,
        }
    }

    fn wait(&mut self, window: &Window, hint: PresentHint) -> Result<(), GpuError> {
        let mut pacer = LeasePacer(window.lease.clone());
        let interval = self.pacing.interval(pacer.refresh());
        let timeout = match self.slot.plan(Instant::now(), hint, interval) {
            Wait::None => return Ok(()),
            Wait::Poll => Duration::ZERO,
            Wait::For(timeout) => timeout,
        };
        let outcome = pacer
            .wait_ready(timeout)
            .map_err(|error| GpuError::DeviceFailure(error.reason))?;
        self.slot.resolve(Instant::now(), outcome, interval);
        for presentation in pacer.take_presented() {
            self.pacing.observe(presentation);
        }
        Ok(())
    }

    fn upload(&mut self, batch: UploadBatch) -> Result<(), GpuError> {
        for TextureUpload { handle, op } in batch.textures {
            match op {
                TextureOp::Create { extent, format } => {
                    let limit = self.capabilities.max_texture_extent;
                    if extent.is_empty() || extent.width > limit || extent.height > limit {
                        return Err(GpuError::UploadRejected(handle));
                    }
                    self.textures.create(handle, extent, format)
                }
                TextureOp::Write { region, data } => {
                    self.textures
                        .write(handle, region.x, region.y, region.extent, &data)
                }
                TextureOp::Release => {
                    self.textures.release(handle);
                    Ok(())
                }
            }
            .map_err(|_| GpuError::UploadRejected(handle))?;
        }
        Ok(())
    }

    fn promote(&self, window: &Window) -> Result<Vulkan, GpuError> {
        let mut gpu = window.open()?;
        for (handle, texture) in self.textures.iter() {
            let extent = texture.extent;
            let create = TextureOp::Create {
                extent,
                format: texture.format,
            };
            let write = TextureOp::Write {
                region: TextureRegion { x: 0, y: 0, extent },
                data: texture.data.clone(),
            };
            gpu.handle.upload(UploadBatch {
                textures: vec![
                    TextureUpload { handle, op: create },
                    TextureUpload { handle, op: write },
                ],
            })?;
        }
        window.lease.trim_buffers();
        window.damage.borrow_mut().take();
        Ok(gpu)
    }

    fn shows(&self, extent: Extent) -> bool {
        matches!(self.shown, Shown::Frame { extent: shown, .. } if shown == extent)
    }

    fn repaint_bounds(&self, extent: Extent, damage: &[Rect]) -> Option<Rect> {
        let whole = Some(extent.bounds());
        match (self.shows(extent), Damage::from_rects(damage, extent)) {
            (false, _) | (true, Damage::Full) => whole,
            (true, Damage::Rects(rects)) => rects
                .as_slice()
                .iter()
                .copied()
                .reduce(PixelRect::union)
                .map(|rect| Rect {
                    x: rect.left as f32,
                    y: rect.top as f32,
                    w: (rect.right - rect.left) as f32,
                    h: (rect.bottom - rect.top) as f32,
                }),
        }
    }

    fn compose(&mut self, extent: Extent, damage: Option<Vec<Rect>>) -> Vec<[i32; 4]> {
        let damage = match (self.shows(extent), damage) {
            (true, Some(rects)) => Damage::from_rects(&rects, extent),
            _ => Damage::Full,
        };
        let rendered = match &self.output {
            Output::Packed => self.frame.bytes(),
            Output::Reference(pixels) => pixels,
        };
        match (&mut self.shown, damage) {
            (Shown::Frame { pixels, .. }, Damage::Rects(rects)) => {
                let stride = extent.width as usize * 4;
                for rect in rects.as_slice() {
                    let left = rect.left as usize * 4;
                    let right = rect.right as usize * 4;
                    for row in rect.top as usize..rect.bottom as usize {
                        let span = row * stride + left..row * stride + right;
                        pixels[span.clone()].copy_from_slice(&rendered[span]);
                    }
                }
                pixel_regions(rects.as_slice())
            }
            (shown, _) => {
                let mut pixels = match std::mem::replace(shown, Shown::Nothing) {
                    Shown::Frame { pixels, .. } => pixels,
                    Shown::Nothing => Vec::new(),
                };
                pixels.clear();
                pixels.extend_from_slice(rendered);
                *shown = Shown::Frame { extent, pixels };
                vec![[0, 0, extent.width as i32, extent.height as i32]]
            }
        }
    }

    fn present(
        &mut self,
        window: &Window,
        damage: Option<Vec<Rect>>,
    ) -> Result<PresentTimes, GpuError> {
        let extent = window.extent;
        let started = Instant::now();
        let regions = self.compose(extent, damage);
        let Shown::Frame { pixels, .. } = &self.shown else {
            unreachable!(
                "invariant: window {} composed a frame before presenting it",
                window.id.raw()
            )
        };
        window
            .lease
            .present_bgra_regions((extent.width, extent.height), pixels, &regions)
            .map_err(|error| GpuError::DeviceFailure(error.to_string()))?;
        self.slot.presented(Instant::now());
        Ok(PresentTimes {
            queued: started.elapsed(),
        })
    }

    fn may_promote(&self, extent: Extent) -> bool {
        matches!(self.gpu, Gpu::Promotable) && (self.presenting.is_none() || !self.shows(extent))
    }

    fn incremental_present(&self) -> bool {
        !matches!(
            (&self.gpu, &self.output),
            (Gpu::Promotable, Output::Reference(_))
        )
    }

    fn render(&mut self, plan: &FramePlan) -> Result<(), GpuError> {
        match self.frame.render(plan, &self.textures) {
            Ok(()) => {
                self.output = Output::Packed;
                Ok(())
            }
            Err(GpuError::Unsupported(_)) if !self.may_promote(plan.extent) => {
                let kernels = self.kernels.get_or_init(Kernels::standard);
                let layer = Frame::new(plan, &self.textures, kernels).run()?;
                let mut pixels = match std::mem::replace(&mut self.output, Output::Packed) {
                    Output::Reference(pixels) => pixels,
                    Output::Packed => Vec::new(),
                };
                pixels.clear();
                let rgba = to_rgba8(&layer);
                for &[r, g, b, a] in rgba.as_chunks::<4>().0 {
                    pixels.extend_from_slice(&[b, g, r, a]);
                }
                self.output = Output::Reference(pixels);
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn release(&mut self, window: &Window) {
        self.frame = BgraFrame::default();
        self.output = Output::Packed;
        self.presenting = None;
        self.shown = Shown::Nothing;
        window.lease.trim_buffers();
    }

    fn system_pressure(&mut self, window: &Window) -> Pressure {
        if let MemoryProbe::Unreadable = self.memory {
            return Pressure::None;
        }
        let read = std::fs::read_to_string("/proc/meminfo");
        match read.as_deref().map(system_memory) {
            Ok(Some(memory)) => pressure(memory),
            Ok(None) => {
                eprintln!(
                    "aqua: window {}: /proc/meminfo lacks MemTotal or MemAvailable, so the shm renderer cannot see memory pressure",
                    window.id.raw()
                );
                self.memory = MemoryProbe::Unreadable;
                Pressure::None
            }
            Err(error) => {
                eprintln!(
                    "aqua: window {}: reading /proc/meminfo failed, so the shm renderer cannot see memory pressure: {error}",
                    window.id.raw()
                );
                self.memory = MemoryProbe::Unreadable;
                Pressure::None
            }
        }
    }
}

struct Vulkan {
    handle: WindowHandle,
    surface: Option<SurfaceId>,
}

impl Vulkan {
    fn surface(&self) -> Result<SurfaceId, GpuError> {
        self.surface.ok_or(GpuError::UnknownSurface(WINDOW_SURFACE))
    }
}

impl Drop for Vulkan {
    fn drop(&mut self) {
        if let Some(surface) = self.surface.take()
            && let Err(error) = self.handle.destroy_surface(surface)
        {
            eprintln!(
                "aqua: destroying the Vulkan surface {} failed: {error}",
                surface.0
            );
        }
    }
}

enum Renderer {
    Direct(Box<Direct>),
    Vulkan(Vulkan),
}

pub(super) struct WindowDevice {
    window: Window,
    renderer: Renderer,
}

impl WindowDevice {
    pub(super) fn new(
        id: WindowId,
        lease: SurfaceLease,
        extent: Extent,
        wiring: &Wiring,
    ) -> Result<Self, String> {
        let window = Window {
            id,
            lease: Rc::new(lease),
            extent,
            alpha: if wiring.clear.alpha < 1.0 {
                Alpha::Premultiplied
            } else {
                Alpha::Opaque
            },
            fonts: wiring.fonts.clone(),
            recovery: wiring.signal.clone(),
            damage: wiring.damage.clone(),
        };
        let options = super::window_options();
        let mode = preference(
            window.lease.supports_shm(),
            std::env::var("AQUA_RENDERER").ok().as_deref(),
            &options.device.preference,
            std::env::var("LIBGL_ALWAYS_SOFTWARE").ok().as_deref(),
        );
        let gpu = match mode {
            Preference::Vulkan => Some(window.open()),
            Preference::Automatic => hardware_hub(options)?.map(|hub| window.join(hub)),
            Preference::Direct => None,
        };
        let renderer = match gpu {
            Some(opened) => Renderer::Vulkan(opened.map_err(|error| error.to_string())?),
            None => Renderer::Direct(Box::new(Direct::new(Gpu::Promotable))),
        };
        Ok(Self { window, renderer })
    }

    pub(super) fn driver(&self) -> Option<&WindowHandle> {
        match &self.renderer {
            Renderer::Direct(_) => None,
            Renderer::Vulkan(gpu) => Some(&gpu.handle),
        }
    }

    pub(super) fn driver_mut(&mut self) -> Option<&mut WindowHandle> {
        match &mut self.renderer {
            Renderer::Direct(_) => None,
            Renderer::Vulkan(gpu) => Some(&mut gpu.handle),
        }
    }

    fn with_vulkan<T>(
        &mut self,
        render: impl FnOnce(&mut Vulkan) -> Result<T, GpuError>,
    ) -> Result<T, GpuError> {
        match &mut self.renderer {
            Renderer::Vulkan(gpu) => render(gpu),
            Renderer::Direct(direct) => {
                if let Gpu::Exhausted = direct.gpu {
                    return Err(GpuError::Unsupported(
                        "Vulkan after every adapter was lost repeatedly",
                    ));
                }
                let mut gpu = direct.promote(&self.window)?;
                let result = render(&mut gpu);
                self.renderer = Renderer::Vulkan(gpu);
                result
            }
        }
    }

    pub(super) fn incremental_present(&self) -> bool {
        match &self.renderer {
            Renderer::Direct(direct) => direct.incremental_present(),
            Renderer::Vulkan(gpu) => gpu.handle.incremental_present(),
        }
    }

    pub(super) fn repaint_bounds(&self, _: SurfaceId, damage: &[Rect]) -> Option<Rect> {
        match &self.renderer {
            Renderer::Direct(direct) => direct.repaint_bounds(self.window.extent, damage),
            Renderer::Vulkan(gpu) => gpu
                .surface
                .and_then(|surface| gpu.handle.repaint_bounds(surface, damage)),
        }
    }

    pub(super) fn service_budget(&mut self) -> bool {
        match &mut self.renderer {
            Renderer::Direct(direct) => direct.system_pressure(&self.window) == Pressure::Hard,
            Renderer::Vulkan(gpu) => gpu.handle.service_budget(),
        }
    }

    pub(super) fn set_hidden(&mut self, hidden: bool) -> bool {
        match (&mut self.renderer, hidden) {
            (Renderer::Direct(direct), true) => {
                direct.release(&self.window);
                true
            }
            (Renderer::Direct(_), false) => false,
            (Renderer::Vulkan(gpu), hidden) => gpu.handle.set_hidden(hidden),
        }
    }

    pub(super) fn owed_frame_in(&self, _: SurfaceId) -> Option<Duration> {
        match &self.renderer {
            Renderer::Direct(_) => None,
            Renderer::Vulkan(gpu) => gpu
                .surface
                .and_then(|surface| gpu.handle.owed_frame_in(surface)),
        }
    }

    pub(super) fn settle_surface(&mut self, _: SurfaceId) -> bool {
        match &mut self.renderer {
            Renderer::Direct(_) => false,
            Renderer::Vulkan(gpu) => gpu
                .surface
                .is_some_and(|surface| gpu.handle.settle_surface(surface)),
        }
    }

    pub(super) fn release_idle(&mut self) {
        match &mut self.renderer {
            Renderer::Direct(direct) => direct.release(&self.window),
            Renderer::Vulkan(gpu) => gpu.handle.release_idle(),
        }
    }
}

impl GpuBackend for WindowDevice {
    type Error = GpuError;

    fn capabilities(&self) -> &GpuCapabilities {
        match &self.renderer {
            Renderer::Direct(direct) => &direct.capabilities,
            Renderer::Vulkan(gpu) => gpu.handle.capabilities(),
        }
    }

    fn create_surface(&mut self, _: SurfaceTarget) -> Result<SurfaceId, GpuError> {
        match &mut self.renderer {
            Renderer::Vulkan(Vulkan { surface: None, .. }) => {
                let reopened = self.window.open()?;
                self.renderer = Renderer::Vulkan(reopened);
                Ok(WINDOW_SURFACE)
            }
            Renderer::Direct(_) | Renderer::Vulkan(_) => {
                Err(GpuError::Unsupported("a Wayland lease owns one window"))
            }
        }
    }

    fn upload(&mut self, batch: UploadBatch) -> Result<(), GpuError> {
        if let Renderer::Direct(direct) = &mut self.renderer {
            let supported = batch.textures.iter().all(|upload| match upload.op {
                TextureOp::Create { format, .. } => {
                    matches!(
                        format,
                        TextureFormat::R8Unorm
                            | TextureFormat::Rgba8Unorm
                            | TextureFormat::Rgba32Float
                    )
                }
                _ => true,
            });
            if supported {
                return direct.upload(batch);
            }
        }
        self.with_vulkan(|gpu| gpu.handle.upload(batch))
    }

    fn execute(&mut self, plan: &FramePlan, _: &FrameInputs) -> Result<FrameReport, GpuError> {
        if let Renderer::Direct(direct) = &mut self.renderer {
            let extent = self.window.extent;
            if plan.extent != extent {
                return Err(GpuError::ExtentMismatch {
                    plan: plan.extent,
                    surface: extent,
                });
            }
            direct.presenting = self.window.damage.borrow_mut().take();
            let started = Instant::now();
            match direct.render(plan) {
                Ok(()) => return Ok(FrameReport::from_plan(plan, started.elapsed())),
                Err(GpuError::Unsupported(_)) if direct.may_promote(extent) => {
                    direct.presenting = None
                }
                Err(error) => return Err(error),
            }
        }
        self.with_vulkan(|gpu| {
            let surface = gpu.surface()?;
            gpu.handle.execute(plan, &FrameInputs::new(surface))
        })
    }

    fn present(&mut self, _: SurfaceId, hint: PresentHint) -> Result<PresentTimes, GpuError> {
        match &mut self.renderer {
            Renderer::Direct(direct) => {
                let damage = direct.presenting.take();
                direct.present(&self.window, damage)
            }
            Renderer::Vulkan(gpu) => gpu.handle.present(gpu.surface()?, hint),
        }
    }

    fn present_with_damage(
        &mut self,
        _: SurfaceId,
        hint: PresentHint,
        damage: &[Rect],
    ) -> Result<PresentTimes, GpuError> {
        match &mut self.renderer {
            Renderer::Direct(direct) => {
                direct.presenting = None;
                direct.present(&self.window, Some(damage.to_vec()))
            }
            Renderer::Vulkan(gpu) => gpu.handle.present_with_damage(gpu.surface()?, hint, damage),
        }
    }

    fn recover(&mut self) -> Result<RecoveryReport, GpuError> {
        let rebuilt = RecoveryReport {
            rebuilt_surfaces: 1,
        };
        match &mut self.renderer {
            Renderer::Direct(direct) => {
                if let Gpu::Promotable = direct.gpu {
                    self.renderer = Renderer::Vulkan(direct.promote(&self.window)?);
                }
                Ok(rebuilt)
            }
            Renderer::Vulkan(gpu) => match gpu.handle.recover() {
                Ok(report) => Ok(report),
                Err(error)
                    if gpu.handle.adapters_exhausted() && self.window.lease.supports_shm() =>
                {
                    eprintln!(
                        "aqua: window {} draws into shared memory from now on: {error}",
                        self.window.id.raw()
                    );
                    self.renderer = Renderer::Direct(Box::new(Direct::new(Gpu::Exhausted)));
                    self.window.recovery.textures_lost();
                    Ok(rebuilt)
                }
                Err(error) => Err(error),
            },
        }
    }

    fn resize_surface(&mut self, _: SurfaceId, extent: Extent) -> Result<(), GpuError> {
        match &mut self.renderer {
            Renderer::Direct(_) => {
                self.window.extent = extent;
                Ok(())
            }
            Renderer::Vulkan(gpu) => {
                gpu.handle.resize_surface(gpu.surface()?, extent)?;
                self.window.extent = extent;
                Ok(())
            }
        }
    }

    fn destroy_surface(&mut self, _: SurfaceId) -> Result<(), GpuError> {
        match &mut self.renderer {
            Renderer::Direct(direct) => {
                direct.release(&self.window);
                Ok(())
            }
            Renderer::Vulkan(gpu) => {
                let surface = gpu.surface()?;
                gpu.handle.destroy_surface(surface)?;
                gpu.surface = None;
                Ok(())
            }
        }
    }

    fn defer_unavailable_frame(&mut self, _: SurfaceId) -> bool {
        match &mut self.renderer {
            Renderer::Direct(_) => false,
            Renderer::Vulkan(gpu) => gpu
                .surface
                .is_some_and(|surface| gpu.handle.defer_unavailable_frame(surface)),
        }
    }

    fn wait_for_frame_slot(&mut self, surface: SurfaceId) -> Result<(), GpuError> {
        self.wait_for_frame_slot_with_hint(surface, PresentHint::Vsync)
    }

    fn wait_for_frame_slot_with_hint(
        &mut self,
        _: SurfaceId,
        hint: PresentHint,
    ) -> Result<(), GpuError> {
        match &mut self.renderer {
            Renderer::Direct(direct) => direct.wait(&self.window, hint),
            Renderer::Vulkan(gpu) => gpu
                .handle
                .wait_for_frame_slot_with_hint(gpu.surface()?, hint),
        }
    }
}
