use aqua_gpu_ref::{raster::to_straight_rgba8, RefBackend};
use aqua_gpu_webgpu::WebGpu;
use aqua_graph::Extent;
use aqua_protocol::{GpuBackend, GpuError, SurfaceId};
use wasm_bindgen::{Clamped, JsCast, JsValue};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData};

use super::{js_error, Viewport};
use crate::render::{
    host::{FrameTarget, GpuFrames},
    link::RenderContext,
    lower::Lowering,
};

pub(super) enum Renderer {
    WebGpu(Box<WebGpu>, SurfaceId),
    Software(Box<RefBackend>, SurfaceId),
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
