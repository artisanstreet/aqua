use std::sync::Arc;
use std::time::Duration;

use aqua_core::{Oklch, Rect};
use aqua_gpu_ref::{raster::to_straight_rgba8, RefBackend};
use aqua_gpu_webgpu::{Submissions, WebGpu};
use aqua_graph::{Extent, FramePlan};
use aqua_protocol::{
    Feedback, FrameId, FrameInputs, FrameReport, GpuBackend, GpuCapabilities, GpuError,
    PresentHint, PresentTimes, RecoveryReport, SurfaceId, SurfaceTarget, UploadBatch,
};
use aqua_runtime::RenderSide;
use aqua_text::{SharedFonts, SharedRuns};
use wasm_bindgen::{Clamped, JsCast, JsValue};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData};

use super::{js_error, Viewport};
use crate::render::{
    host::{DamageSlot, FrameTarget, GpuFrames, Repaint},
    link::RenderContext,
    lower::Lowering,
};

pub(super) enum Renderer {
    WebGpu(Box<WebGpu>, SurfaceId),
    Software(Box<RefBackend>, SurfaceId),
}

#[derive(Clone)]
pub(super) enum Completion {
    Immediate,
    Tracked(Arc<Submissions>),
}

impl Completion {
    pub(super) fn pending(&self) -> bool {
        match self {
            Self::Immediate => false,
            Self::Tracked(submissions) => submissions.pending(),
        }
    }

    pub(super) fn wake_with(&self, waker: aqua_gpu_webgpu::SubmissionWaker) {
        match self {
            Self::Immediate => {}
            Self::Tracked(submissions) => submissions.set_waker(waker),
        }
    }
}

pub(super) struct Wiring {
    pub(super) fonts: SharedFonts,
    pub(super) runs: SharedRuns,
    pub(super) clear: Oklch,
    pub(super) reduced_motion: bool,
}

impl Renderer {
    pub(super) async fn prepare(
        canvas: &HtmlCanvasElement,
        viewport: Viewport,
    ) -> Result<Self, JsValue> {
        match WebGpu::new(canvas.clone()).await {
            Ok(mut gpu) => {
                let surface = gpu.attach_canvas(viewport.physical).map_err(js_error)?;
                Ok(Self::WebGpu(Box::new(gpu), surface))
            }
            Err(error) => {
                web_sys::console::warn_2(
                    &JsValue::from_str("Aqua is using software rendering"),
                    &js_error(error),
                );
                let context = canvas
                    .get_context("2d")?
                    .ok_or_else(|| JsValue::from_str("Aqua requires a WebGPU or 2D canvas"))?
                    .dyn_into::<CanvasRenderingContext2d>()?;
                let target = canvas.clone();
                let mut gpu = RefBackend::new();
                let surface = gpu
                    .create_presented_surface(viewport.physical, move |layer| {
                        let width = layer.width as u32;
                        let height = layer.height as u32;
                        if target.width() != width || target.height() != height {
                            target.set_width(width);
                            target.set_height(height);
                        }
                        let rgba = to_straight_rgba8(layer);
                        let image = ImageData::new_with_u8_clamped_array_and_sh(
                            Clamped(&rgba),
                            width,
                            height,
                        )
                        .map_err(canvas_error)?;
                        context
                            .put_image_data(&image, 0.0, 0.0)
                            .map_err(canvas_error)
                    })
                    .map_err(js_error)?;
                Ok(Self::Software(Box::new(gpu), surface))
            }
        }
    }

    pub(super) fn max_extent(&self) -> u32 {
        match self {
            Self::WebGpu(gpu, _) => gpu.capabilities().max_texture_extent,
            Self::Software(gpu, _) => gpu.capabilities().max_texture_extent,
        }
    }

    pub(super) fn completion(&self) -> Completion {
        match self {
            Self::WebGpu(gpu, _) => Completion::Tracked(gpu.submissions()),
            Self::Software(..) => Completion::Immediate,
        }
    }

    pub(super) fn frames(
        self,
        extent: Extent,
        wiring: Wiring,
        context: RenderContext,
    ) -> Box<dyn FrameTarget> {
        let RenderContext {
            externals, stats, ..
        } = context;
        let Wiring {
            fonts,
            runs,
            clear,
            reduced_motion,
        } = wiring;
        let lowering = Lowering::new(fonts, runs.clone())
            .with_clear(clear)
            .with_reduced_motion(reduced_motion);
        match self {
            Self::WebGpu(gpu, surface) => {
                let damage: DamageSlot = DamageSlot::default();
                let device = DamagedCanvas {
                    gpu: *gpu,
                    damage: damage.clone(),
                };
                Box::new(CanvasFrames(
                    GpuFrames::new(device, surface, extent, lowering, externals, stats)
                        .with_hint(PresentHint::Vsync)
                        .with_damage(damage, runs)
                        .with_repaint_probe(|device, surface, damage| {
                            device.gpu.repaint_bounds(surface, damage)
                        })
                        .with_idle_release(|device| device.gpu.release_idle())
                        .with_visibility(|device, hidden| {
                            if hidden {
                                device.gpu.release_idle();
                            }
                            hidden
                        }),
                ))
            }
            Self::Software(gpu, surface) => Box::new(CanvasFrames(
                GpuFrames::new(*gpu, surface, extent, lowering, externals, stats)
                    .with_visibility(|_, hidden| hidden),
            )),
        }
    }
}

struct CanvasFrames<T>(T);

impl<T: FrameTarget> FrameTarget for CanvasFrames<T> {
    fn paced(&self) -> bool {
        self.0.paced()
    }

    fn animation_interval(&self, fallback: Duration) -> Duration {
        self.0.animation_interval(fallback)
    }

    fn wait_frame(&mut self) {
        self.0.wait_frame();
    }

    fn present(&mut self, side: &mut RenderSide, frame: FrameId) -> Vec<Feedback> {
        self.0.present(side, frame)
    }

    fn invalidate(&mut self) {
        self.0.invalidate();
    }

    fn startup_pending(&self) -> bool {
        self.0.startup_pending()
    }

    fn startup_step(&mut self) {
        self.0.startup_step();
    }

    fn maintenance_in(&self) -> Option<Duration> {
        self.0.maintenance_in()
    }

    fn maintenance(&mut self) -> bool {
        self.0.maintenance()
    }

    fn idle_trim_in(&mut self) -> Option<Duration> {
        self.0.idle_trim_in()
    }

    fn visibility(&mut self, hidden: bool) {
        self.0.visibility(hidden);
    }

    fn repaint(&self) -> Repaint {
        match self.0.repaint() {
            Repaint::Animating => Repaint::Heavy,
            other => other,
        }
    }
}

struct DamagedCanvas {
    gpu: WebGpu,
    damage: DamageSlot,
}

impl GpuBackend for DamagedCanvas {
    type Error = GpuError;

    fn capabilities(&self) -> &GpuCapabilities {
        self.gpu.capabilities()
    }

    fn create_surface(&mut self, target: SurfaceTarget) -> Result<SurfaceId, GpuError> {
        self.gpu.create_surface(target)
    }

    fn upload(&mut self, batch: UploadBatch) -> Result<(), GpuError> {
        self.gpu.upload(batch)
    }

    fn execute(&mut self, plan: &FramePlan, inputs: &FrameInputs) -> Result<FrameReport, GpuError> {
        let damage: Option<Vec<Rect>> = self.damage.borrow_mut().take();
        match damage {
            Some(rects) => self.gpu.execute_damaged(plan, inputs, &rects),
            None => self.gpu.execute(plan, inputs),
        }
    }

    fn present(&mut self, surface: SurfaceId, hint: PresentHint) -> Result<PresentTimes, GpuError> {
        self.gpu.present(surface, hint)
    }

    fn recover(&mut self) -> Result<RecoveryReport, GpuError> {
        self.gpu.recover()
    }

    fn resize_surface(&mut self, surface: SurfaceId, extent: Extent) -> Result<(), GpuError> {
        self.gpu.resize_surface(surface, extent)
    }

    fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), GpuError> {
        self.gpu.destroy_surface(surface)
    }
}

fn canvas_error(error: JsValue) -> GpuError {
    GpuError::DeviceFailure(format!(
        "draw a software frame on the browser canvas: {error:?}"
    ))
}
