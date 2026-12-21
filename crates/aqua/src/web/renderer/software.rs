mod patch;
mod raster;
mod worker;

use std::{cell::RefCell, rc::Rc, sync::Arc};

use aqua_core::Rect;
use aqua_gpu_ref::{
    raster::{to_straight_rgba8, to_straight_rgba8_region},
    RefBackend,
};
use aqua_gpu_webgpu::{damage_bounds, Retained, Submissions};
use aqua_graph::{Extent, FramePlan, PassKind};
use aqua_protocol::{
    FrameInputs, FrameReport, GpuBackend, GpuCapabilities, GpuError, PresentHint, PresentTimes,
    RecoveryReport, SurfaceId, SurfaceTarget, TextureRegion, UploadBatch,
};
use wasm_bindgen::{Clamped, JsCast, JsValue};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData, Url};
use web_time::Instant;

use super::{canvas_error, js_error, DamageSlot};
use worker::RasterWorker;

struct Canvas {
    target: HtmlCanvasElement,
    context: CanvasRenderingContext2d,
}

impl Canvas {
    fn extent(&self) -> Extent {
        Extent::new(self.target.width(), self.target.height())
    }

    fn show(
        &self,
        extent: Extent,
        region: TextureRegion,
        image: &ImageData,
    ) -> Result<(), GpuError> {
        if self.extent() != extent {
            self.target.set_width(extent.width);
            self.target.set_height(extent.height);
        }
        self.context
            .put_image_data(image, f64::from(region.x), f64::from(region.y))
            .map_err(canvas_error)
    }
}

enum Raster {
    OnPage,
    Available(RasterWorker),
    Busy,
}

pub(in crate::web) struct Page {
    canvas: Canvas,
    local: RefCell<RefBackend>,
    worker: RefCell<Raster>,
    submissions: Arc<Submissions>,
}

impl Page {
    fn show(&self, surface: SurfaceId, region: TextureRegion) -> Result<(), GpuError> {
        let device = self.local.borrow();
        let (extent, layer) = device.pixels(surface)?;
        let rgba = to_straight_rgba8_region(layer, region)?;
        let image = ImageData::new_with_u8_clamped_array_and_sh(
            Clamped(&rgba),
            region.extent.width,
            region.extent.height,
        )
        .map_err(canvas_error)?;
        self.canvas.show(extent, region, &image)
    }

    fn dispatch(
        self: &Rc<Self>,
        retry: Option<(FramePlan, TextureRegion)>,
        inputs: FrameInputs,
        packet: Vec<u8>,
    ) {
        let worker = match self.worker.replace(Raster::Busy) {
            Raster::Available(worker) => worker,
            Raster::OnPage | Raster::Busy => {
                unreachable!("invariant: dispatch requires an idle raster worker")
            }
        };
        let started = Instant::now();
        let ticket = self.submissions.begin();
        let page = Rc::downgrade(self);
        wasm_bindgen_futures::spawn_local(async move {
            let reply = worker.draw(&packet).await;
            let Some(page) = page.upgrade() else {
                return;
            };
            let result = reply.map_err(canvas_error).and_then(|pixels| match &retry {
                Some((plan, region)) => {
                    let image = ImageData::new_with_js_u8_clamped_array_and_sh(
                        &pixels,
                        region.extent.width,
                        region.extent.height,
                    )
                    .map_err(canvas_error)?;
                    page.canvas.show(plan.extent, *region, &image)
                }
                None => Ok(()),
            });
            if let Err(error) = result {
                page.worker.replace(Raster::OnPage);
                warn(&js_error(error));
                if let Some((plan, region)) = retry {
                    let replay = page.local.borrow_mut().execute(&plan, &inputs);
                    if let Err(error) = replay.and_then(|_| page.show(inputs.surface, region)) {
                        web_sys::console::error_1(&js_error(error));
                    }
                }
            } else {
                page.worker.replace(Raster::Available(worker));
            }
            page.submissions.finish(ticket, started.elapsed());
        });
    }
}

enum Presentation {
    Local(TextureRegion),
    InFlight,
    Idle,
}

pub(super) struct Software {
    capabilities: GpuCapabilities,
    page: Rc<Page>,
    uploads: UploadBatch,
    damage: DamageSlot,
    presentation: Presentation,
}

fn warn(error: &JsValue) {
    web_sys::console::warn_2(
        &"Aqua switched to software rendering on the page".into(),
        error,
    );
}

impl Page {
    pub(super) async fn open(
        target: &HtmlCanvasElement,
        extent: Extent,
        module: Option<&Url>,
    ) -> Result<(Self, SurfaceId), JsValue> {
        let context = target
            .get_context("2d")?
            .ok_or_else(|| JsValue::from_str("Aqua requires a WebGPU or 2D canvas"))?
            .dyn_into::<CanvasRenderingContext2d>()?;
        let mut local = RefBackend::new();
        let surface = local
            .create_surface(SurfaceTarget::Offscreen(extent))
            .map_err(js_error)?;
        let worker = match module {
            Some(entry) => match RasterWorker::open(entry).await {
                Ok(worker) => Raster::Available(worker),
                Err(error) => {
                    warn(&error);
                    Raster::OnPage
                }
            },
            None => Raster::OnPage,
        };
        let page = Self {
            canvas: Canvas {
                target: target.clone(),
                context,
            },
            local: RefCell::new(local),
            worker: RefCell::new(worker),
            submissions: Arc::default(),
        };
        Ok((page, surface))
    }

    pub(super) fn max_extent(&self) -> u32 {
        self.local.borrow().capabilities().max_texture_extent
    }

    pub(super) fn into_backend(self, damage: DamageSlot) -> Software {
        let capabilities = self.local.borrow().capabilities().clone();
        Software {
            capabilities,
            page: Rc::new(self),
            uploads: UploadBatch::default(),
            damage,
            presentation: Presentation::Idle,
        }
    }

    pub(super) fn submissions(&self) -> Arc<Submissions> {
        self.submissions.clone()
    }
}

impl Software {
    pub(super) fn bounds(&self, damage: &[Rect]) -> Option<Rect> {
        damage_bounds(damage, Retained::Current, self.page.canvas.extent())
    }
}

impl super::motion::Painter for Software {
    fn epoch(&self) -> u64 {
        0
    }

    fn paint(&mut self, canvas: &HtmlCanvasElement, plan: &FramePlan) -> Result<(), GpuError> {
        let mut device = self.page.local.borrow_mut();
        let id = device.create_surface(SurfaceTarget::Offscreen(plan.extent))?;
        let frame = device
            .execute(plan, &FrameInputs::new(id))
            .and_then(|_| device.pixels(id))
            .map(|(_, pixels)| to_straight_rgba8(pixels));
        device.destroy_surface(id)?;
        let image = ImageData::new_with_u8_clamped_array_and_sh(
            Clamped(&frame?),
            plan.extent.width,
            plan.extent.height,
        )
        .map_err(canvas_error)?;
        let context = canvas
            .get_context("2d")
            .map_err(canvas_error)?
            .ok_or(GpuError::Unsupported("browser layer without a 2D canvas"))?
            .dyn_into::<CanvasRenderingContext2d>()
            .map_err(|value| canvas_error(value.into()))?;
        context
            .put_image_data(&image, 0.0, 0.0)
            .map_err(canvas_error)
    }
}

impl GpuBackend for Software {
    type Error = GpuError;

    fn capabilities(&self) -> &GpuCapabilities {
        &self.capabilities
    }

    fn create_surface(&mut self, target: SurfaceTarget) -> Result<SurfaceId, GpuError> {
        self.page.local.borrow_mut().create_surface(target)
    }

    fn upload(&mut self, batch: UploadBatch) -> Result<(), GpuError> {
        if !matches!(*self.page.worker.borrow(), Raster::OnPage) {
            self.uploads.textures.extend(batch.textures.iter().cloned());
        }
        self.page.local.borrow_mut().upload(batch)
    }

    fn execute(&mut self, plan: &FramePlan, inputs: &FrameInputs) -> Result<FrameReport, GpuError> {
        let start = Instant::now();
        let damage = self.damage.borrow_mut().take();
        let (plan, region) = patch::prepare(plan, damage.as_deref());
        if !matches!(*self.page.worker.borrow(), Raster::OnPage) {
            let local = plan
                .passes
                .iter()
                .any(|pass| matches!(pass.kind, PassKind::Custom(_)));
            let frame = (!local).then_some((&*plan, region));
            if frame.is_some() || !self.uploads.textures.is_empty() {
                let uploads = std::mem::take(&mut self.uploads);
                let packet = postcard::to_allocvec(&(uploads, frame)).map_err(|error| {
                    GpuError::DeviceFailure(format!("encode raster frame: {error}"))
                })?;
                if !local {
                    let report = FrameReport::from_plan(&plan, start.elapsed());
                    self.page
                        .dispatch(Some((plan.into_owned(), region)), *inputs, packet);
                    self.presentation = Presentation::InFlight;
                    return Ok(report);
                }
                self.page.dispatch(None, *inputs, packet);
            }
        }
        self.presentation = Presentation::Local(region);
        self.page.local.borrow_mut().execute(&plan, inputs)
    }

    fn present(&mut self, surface: SurfaceId, hint: PresentHint) -> Result<PresentTimes, GpuError> {
        match self.presentation {
            Presentation::Local(region) => {
                self.page.show(surface, region)?;
                self.page.local.borrow_mut().present(surface, hint)
            }
            Presentation::InFlight => Ok(PresentTimes::default()),
            Presentation::Idle => Err(GpuError::DeviceFailure(
                "browser surface has no executed frame".into(),
            )),
        }
    }

    fn recover(&mut self) -> Result<RecoveryReport, GpuError> {
        self.page.local.borrow_mut().recover()
    }

    fn resize_surface(&mut self, surface: SurfaceId, extent: Extent) -> Result<(), GpuError> {
        self.page.local.borrow_mut().resize_surface(surface, extent)
    }

    fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), GpuError> {
        self.page.local.borrow_mut().destroy_surface(surface)
    }
}
