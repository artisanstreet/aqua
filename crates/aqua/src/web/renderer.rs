use aqua_gpu_ref::{raster::to_straight_rgba8, RefBackend};
use aqua_gpu_webgpu::WebGpu;
use aqua_graph::Extent;
use aqua_protocol::{GpuError, SurfaceId};
use wasm_bindgen::{Clamped, JsCast, JsValue};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData, Window};

use super::{js_error, Viewport};
use crate::render::{
    host::{FrameTarget, GpuFrames},
    link::RenderContext,
    lower::Lowering,
};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Density {
    Device,
    Logical,
}

impl Density {
    pub(super) fn scale(self, browser: &Window) -> f64 {
        match self {
            Self::Device => browser.device_pixel_ratio().max(1.0),
            Self::Logical => 1.0,
        }
    }
}

pub(super) enum Renderer {
    WebGpu(Box<WebGpu>, SurfaceId),
    Software(Box<RefBackend>, SurfaceId),
}

impl Renderer {
    pub(super) async fn prepare(
        browser: &Window,
        canvas: &HtmlCanvasElement,
    ) -> Result<(Viewport, Self), JsValue> {
        match WebGpu::new(canvas.clone()).await {
            Ok(mut gpu) => {
                let viewport = Viewport::measure(browser, canvas, Density::Device);
                viewport.apply(canvas);
                let surface = gpu.attach_canvas(viewport.physical).map_err(js_error)?;
                Ok((viewport, Self::WebGpu(Box::new(gpu), surface)))
            }
            Err(error) => {
                web_sys::console::warn_2(
                    &JsValue::from_str("Aqua is using software rendering"),
                    &js_error(error),
                );
                let viewport = Viewport::measure(browser, canvas, Density::Logical);
                viewport.apply(canvas);
                let context = canvas
                    .get_context("2d")?
                    .ok_or_else(|| JsValue::from_str("Aqua requires a WebGPU or 2D canvas"))?
                    .dyn_into::<CanvasRenderingContext2d>()?;
                let mut gpu = RefBackend::new();
                let surface = gpu
                    .create_presented_surface(viewport.physical, move |layer| {
                        let rgba = to_straight_rgba8(layer);
                        let image = ImageData::new_with_u8_clamped_array_and_sh(
                            Clamped(&rgba),
                            layer.width as u32,
                            layer.height as u32,
                        )
                        .map_err(canvas_error)?;
                        context
                            .put_image_data(&image, 0.0, 0.0)
                            .map_err(canvas_error)
                    })
                    .map_err(js_error)?;
                Ok((viewport, Self::Software(Box::new(gpu), surface)))
            }
        }
    }

    pub(super) fn frames(
        self,
        extent: Extent,
        lowering: Lowering,
        context: RenderContext,
    ) -> Box<dyn FrameTarget> {
        let RenderContext {
            externals, stats, ..
        } = context;
        match self {
            Self::WebGpu(gpu, surface) => Box::new(GpuFrames::new(
                *gpu, surface, extent, lowering, externals, stats,
            )),
            Self::Software(gpu, surface) => Box::new(GpuFrames::new(
                *gpu, surface, extent, lowering, externals, stats,
            )),
        }
    }
}

fn canvas_error(error: JsValue) -> GpuError {
    GpuError::DeviceFailure(format!(
        "draw a software frame on the browser canvas: {error:?}"
    ))
}
