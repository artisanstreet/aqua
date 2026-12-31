mod motion;
mod software;

use std::sync::Arc;

use aqua_core::{Oklch, Rect};
use aqua_gpu_webgpu::{Submissions, WebGpu};
use aqua_graph::{Extent, FramePlan};
use aqua_protocol::{
    FrameInputs, FrameReport, GpuBackend, GpuCapabilities, GpuError, PresentHint, PresentTimes,
    RecoveryReport, SurfaceId, SurfaceTarget, UploadBatch,
};
use aqua_text::{SharedFonts, SharedRuns};
use software::Page;
use wasm_bindgen::JsValue;
use web_sys::{HtmlCanvasElement, HtmlElement, Url};

use super::viewport::{MAX_SCALE, SOFTWARE_MAX_SCALE};
use super::{js_error, Viewport};
use crate::render::{
    host::{DamageSlot, FrameTarget, GpuFrames},
    link::RenderContext,
    lower::Lowering,
};

pub(super) enum Renderer {
    WebGpu(Box<WebGpu>, SurfaceId),
    Software(Box<Page>, SurfaceId),
}

pub(super) struct Wiring {
    pub(super) fonts: SharedFonts,
    pub(super) runs: SharedRuns,
    pub(super) motion: HtmlElement,
    pub(super) clear: Oklch,
    pub(super) reduced_motion: bool,
}

impl Renderer {
    pub(super) async fn prepare(
        canvas: &HtmlCanvasElement,
        gpu_viewport: Viewport,
        software_viewport: Viewport,
        module: Option<&Url>,
    ) -> Result<Self, JsValue> {
        match WebGpu::new(canvas.clone()).await {
            Ok(mut gpu) => {
                let surface = gpu.attach_canvas(gpu_viewport.physical).map_err(js_error)?;
                Ok(Self::WebGpu(Box::new(gpu), surface))
            }
            Err(error) => {
                web_sys::console::warn_2(
                    &JsValue::from_str("Aqua is using software rendering"),
                    &js_error(error),
                );
                let (gpu, surface) = Page::open(canvas, software_viewport.physical, module).await?;
                Ok(Self::Software(Box::new(gpu), surface))
            }
        }
    }

    pub(super) fn max_extent(&self) -> u32 {
        match self {
            Self::WebGpu(gpu, _) => gpu.capabilities().max_texture_extent,
            Self::Software(page, _) => page.max_extent(),
        }
    }

    pub(super) fn max_scale(&self) -> f64 {
        match self {
            Self::WebGpu(..) => MAX_SCALE,
            Self::Software(..) => SOFTWARE_MAX_SCALE,
        }
    }

    pub(super) fn submissions(&self) -> Arc<Submissions> {
        match self {
            Self::WebGpu(gpu, _) => gpu.submissions(),
            Self::Software(gpu, _) => gpu.submissions(),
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
            motion,
            clear,
            reduced_motion,
        } = wiring;
        let lowering = Lowering::new(fonts, runs.clone())
            .with_clear(clear)
            .with_reduced_motion(reduced_motion);
        match self {
            Self::WebGpu(gpu, surface) => {
                let damage = DamageSlot::default();
                let device = DamagedCanvas {
                    gpu: *gpu,
                    damage: damage.clone(),
                };
                let paints_layers = device.gpu.paints_layers();
                let frames =
                    GpuFrames::new(device, surface, extent, lowering, externals, stats).on_page();
                let frames = match paints_layers {
                    true => frames.with_layers(motion::compositor(motion)),
                    false => frames,
                };
                Box::new(
                    frames
                        .with_damage(damage, runs)
                        .with_repaint_probe(|device, surface, damage| {
                            device.gpu.repaint_bounds(surface, damage)
                        })
                        .with_idle_release(|device| device.gpu.release_idle())
                        .with_maintenance(|device| device.gpu.maintain())
                        .with_pressure(|device| device.gpu.service_budget())
                        .with_visibility(|device, hidden| {
                            if hidden {
                                device.gpu.release_idle();
                            }
                            hidden
                        }),
                )
            }
            Self::Software(gpu, surface) => {
                let damage = DamageSlot::default();
                let device = gpu.into_backend(damage.clone());
                Box::new(
                    GpuFrames::new(device, surface, extent, lowering, externals, stats)
                        .on_page()
                        .with_layers(motion::compositor(motion))
                        .with_damage(damage, runs)
                        .with_repaint_probe(|device, _, damage| device.bounds(damage))
                        .with_visibility(|_, hidden| hidden),
                )
            }
        }
    }
}

struct DamagedCanvas {
    gpu: WebGpu,
    damage: DamageSlot,
}

impl motion::Painter for DamagedCanvas {
    fn epoch(&self) -> u64 {
        self.gpu.epoch()
    }

    fn paint(&mut self, canvas: &HtmlCanvasElement, plan: &FramePlan) -> Result<(), GpuError> {
        self.gpu.paint_layer(canvas, plan)
    }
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
