use std::rc::Rc;
use std::time::{Duration, Instant};

use aqua_core::Rect;
use aqua_gpu_ref::{frame::BgraFrame, sprites::Textures};
use aqua_gpu_vulkan::hal::selection::AdapterPreference;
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
        Ok(Vulkan { handle, surface })
    }
}

struct Direct {
    window: Window,
    frame: BgraFrame,
    textures: Textures,
    capabilities: GpuCapabilities,
    slot: FrameSlot,
    pacing: Pacer,
}

impl Direct {
    fn new(window: Window) -> Self {
        Self {
            window,
            frame: BgraFrame::default(),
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
        }
    }

    fn wait(&mut self, hint: PresentHint) -> Result<(), GpuError> {
        let mut pacer = LeasePacer(self.window.lease.clone());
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

    fn promote(&self) -> Result<Vulkan, GpuError> {
        let mut gpu = self.window.open()?;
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
        self.window.lease.trim_buffers();
        self.window.damage.borrow_mut().take();
        Ok(gpu)
    }

    fn present(&mut self) -> Result<PresentTimes, GpuError> {
        let extent = self.window.extent;
        let started = Instant::now();
        self.window
            .lease
            .present_bgra((extent.width, extent.height), self.frame.bytes())
            .map_err(|error| GpuError::DeviceFailure(error.to_string()))?;
        self.slot.presented(Instant::now());
        Ok(PresentTimes {
            queued: started.elapsed(),
        })
    }
}

struct Vulkan {
    handle: WindowHandle,
    surface: SurfaceId,
}

impl Drop for Vulkan {
    fn drop(&mut self) {
        let _ = self.handle.destroy_surface(self.surface);
    }
}

enum Renderer {
    Direct(Box<Direct>),
    Vulkan(Vulkan),
}

pub(super) struct WindowDevice(Renderer);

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
        match gpu {
            Some(opened) => opened
                .map(|gpu| Self(Renderer::Vulkan(gpu)))
                .map_err(|error| error.to_string()),
            None => Ok(Self(Renderer::Direct(Box::new(Direct::new(window))))),
        }
    }

    pub(super) fn driver(&self) -> Option<&WindowHandle> {
        match &self.0 {
            Renderer::Direct(_) => None,
            Renderer::Vulkan(gpu) => Some(&gpu.handle),
        }
    }

    fn with_vulkan<T>(
        &mut self,
        render: impl FnOnce(&mut Vulkan) -> Result<T, GpuError>,
    ) -> Result<T, GpuError> {
        match &mut self.0 {
            Renderer::Vulkan(gpu) => render(gpu),
            Renderer::Direct(direct) => {
                let mut gpu = direct.promote()?;
                let result = render(&mut gpu);
                self.0 = Renderer::Vulkan(gpu);
                result
            }
        }
    }

    pub(super) fn driver_mut(&mut self) -> Option<&mut WindowHandle> {
        match &mut self.0 {
            Renderer::Direct(_) => None,
            Renderer::Vulkan(gpu) => Some(&mut gpu.handle),
        }
    }

    pub(super) fn repaint_bounds(&self, _: SurfaceId, damage: &[Rect]) -> Option<Rect> {
        match &self.0 {
            Renderer::Direct(_) => None,
            Renderer::Vulkan(gpu) => gpu.handle.repaint_bounds(gpu.surface, damage),
        }
    }

    pub(super) fn owed_frame_in(&self, _: SurfaceId) -> Option<Duration> {
        match &self.0 {
            Renderer::Direct(_) => None,
            Renderer::Vulkan(gpu) => gpu.handle.owed_frame_in(gpu.surface),
        }
    }

    pub(super) fn settle_surface(&mut self, _: SurfaceId) -> bool {
        match &mut self.0 {
            Renderer::Direct(_) => false,
            Renderer::Vulkan(gpu) => gpu.handle.settle_surface(gpu.surface),
        }
    }

    pub(super) fn release_idle(&mut self) {
        match &mut self.0 {
            Renderer::Direct(direct) => {
                direct.frame = BgraFrame::default();
                direct.window.lease.trim_buffers();
            }
            Renderer::Vulkan(gpu) => gpu.handle.release_idle(),
        }
    }
}

impl GpuBackend for WindowDevice {
    type Error = GpuError;

    fn capabilities(&self) -> &GpuCapabilities {
        match &self.0 {
            Renderer::Direct(direct) => &direct.capabilities,
            Renderer::Vulkan(gpu) => gpu.handle.capabilities(),
        }
    }

    fn create_surface(&mut self, _: SurfaceTarget) -> Result<SurfaceId, GpuError> {
        Err(GpuError::Unsupported("a Wayland lease owns one window"))
    }

    fn upload(&mut self, batch: UploadBatch) -> Result<(), GpuError> {
        if let Renderer::Direct(direct) = &mut self.0 {
            let supported = batch.textures.iter().all(|upload| match upload.op {
                TextureOp::Create { format, .. } => {
                    matches!(format, TextureFormat::R8Unorm | TextureFormat::Rgba8Unorm)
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
        if let Renderer::Direct(direct) = &mut self.0 {
            if plan.extent != direct.window.extent {
                return Err(GpuError::ExtentMismatch {
                    plan: plan.extent,
                    surface: direct.window.extent,
                });
            }
            let started = Instant::now();
            match direct.frame.render(plan, &direct.textures) {
                Ok(()) => return Ok(FrameReport::from_plan(plan, started.elapsed())),
                Err(GpuError::Unsupported(_)) => {}
                Err(error) => return Err(error),
            }
        }
        self.with_vulkan(|gpu| gpu.handle.execute(plan, &FrameInputs::new(gpu.surface)))
    }

    fn present(&mut self, _: SurfaceId, hint: PresentHint) -> Result<PresentTimes, GpuError> {
        match &mut self.0 {
            Renderer::Direct(direct) => direct.present(),
            Renderer::Vulkan(gpu) => gpu.handle.present(gpu.surface, hint),
        }
    }

    fn recover(&mut self) -> Result<RecoveryReport, GpuError> {
        match &mut self.0 {
            Renderer::Direct(direct) => {
                self.0 = Renderer::Vulkan(direct.promote()?);
                Ok(RecoveryReport {
                    rebuilt_surfaces: 1,
                })
            }
            Renderer::Vulkan(gpu) => gpu.handle.recover(),
        }
    }

    fn resize_surface(&mut self, _: SurfaceId, extent: Extent) -> Result<(), GpuError> {
        match &mut self.0 {
            Renderer::Direct(direct) => {
                direct.window.extent = extent;
                Ok(())
            }
            Renderer::Vulkan(gpu) => gpu.handle.resize_surface(gpu.surface, extent),
        }
    }

    fn defer_unavailable_frame(&mut self, _: SurfaceId) -> bool {
        match &mut self.0 {
            Renderer::Direct(_) => false,
            Renderer::Vulkan(gpu) => gpu.handle.defer_unavailable_frame(gpu.surface),
        }
    }

    fn wait_for_frame_slot_with_hint(
        &mut self,
        _: SurfaceId,
        hint: PresentHint,
    ) -> Result<(), GpuError> {
        match &mut self.0 {
            Renderer::Direct(direct) => direct.wait(hint),
            Renderer::Vulkan(gpu) => gpu.handle.wait_for_frame_slot_with_hint(gpu.surface, hint),
        }
    }
}
