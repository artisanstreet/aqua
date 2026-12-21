use aqua_gpu_ref::{raster::to_straight_rgba8_region, RefBackend};
use aqua_graph::{Extent, FramePlan};
use aqua_protocol::{
    FrameInputs, GpuBackend, SurfaceId, SurfaceTarget, TextureRegion, UploadBatch,
};
use wasm_bindgen::{prelude::wasm_bindgen, Clamped, JsValue};

use crate::web::js_error;

#[wasm_bindgen]
pub struct AquaRaster {
    gpu: RefBackend,
    extent: Extent,
    surface: SurfaceId,
}

#[wasm_bindgen]
impl AquaRaster {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Result<AquaRaster, JsValue> {
        let mut gpu = RefBackend::new();
        let extent = Extent::new(1, 1);
        let surface = gpu
            .create_surface(SurfaceTarget::Offscreen(extent))
            .map_err(js_error)?;
        Ok(Self {
            gpu,
            extent,
            surface,
        })
    }

    pub fn draw(&mut self, packet: &[u8]) -> Result<Clamped<Vec<u8>>, JsValue> {
        let (uploads, frame): (UploadBatch, Option<(FramePlan, TextureRegion)>) =
            postcard::from_bytes(packet).map_err(js_error)?;
        self.gpu.upload(uploads).map_err(js_error)?;
        let Some((plan, region)) = frame else {
            return Ok(Clamped(Vec::new()));
        };
        if self.extent != plan.extent {
            self.gpu
                .resize_surface(self.surface, plan.extent)
                .map_err(js_error)?;
            self.extent = plan.extent;
        }
        self.gpu
            .execute(&plan, &FrameInputs::new(self.surface))
            .map_err(js_error)?;
        let (_, layer) = self.gpu.pixels(self.surface).map_err(js_error)?;
        Ok(Clamped(
            to_straight_rgba8_region(layer, region).map_err(js_error)?,
        ))
    }
}
