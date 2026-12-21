mod raster;
mod worker;

use std::{cell::RefCell, rc::Rc, sync::Arc};

use aqua_gpu_ref::{raster::to_straight_rgba8, RefBackend};
use aqua_gpu_webgpu::Submissions;
use aqua_graph::{Extent, FramePlan, PassKind};
use aqua_protocol::{
    FrameInputs, FrameReport, GpuBackend, GpuCapabilities, GpuError, PresentHint, PresentTimes,
    RecoveryReport, SurfaceId, SurfaceTarget, UploadBatch,
};
use wasm_bindgen::{Clamped, JsCast, JsValue};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData, Url};
use web_time::Instant;

use super::{canvas_error, js_error, Completion};
use worker::RasterWorker;

struct Canvas {
    target: HtmlCanvasElement,
    context: CanvasRenderingContext2d,
}

impl Canvas {
    fn show(&self, image: &ImageData) -> Result<(), GpuError> {
        if self.target.width() != image.width() || self.target.height() != image.height() {
            self.target.set_width(image.width());
            self.target.set_height(image.height());
        }
        self.context
            .put_image_data(image, 0.0, 0.0)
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
    fn show(&self, surface: SurfaceId) -> Result<(), GpuError> {
        let device = self.local.borrow();
        let (extent, layer) = device.pixels(surface)?;
        let rgba = to_straight_rgba8(layer);
        let image = ImageData::new_with_u8_clamped_array_and_sh(
            Clamped(&rgba),
            extent.width,
            extent.height,
        )
        .map_err(canvas_error)?;
        self.canvas.show(&image)
    }

    fn dispatch(self: &Rc<Self>, plan: Option<&FramePlan>, inputs: FrameInputs, packet: Vec<u8>) {
        let worker = match self.worker.replace(Raster::Busy) {
            Raster::Available(worker) => worker,
            Raster::OnPage | Raster::Busy => {
                unreachable!("invariant: dispatch requires an idle raster worker")
            }
        };
        let started = Instant::now();
        let ticket = self.submissions.begin();
        let page = Rc::downgrade(self);
        let retry = plan.cloned();
        wasm_bindgen_futures::spawn_local(async move {
            let reply = worker.draw(&packet).await;
            let Some(page) = page.upgrade() else {
                return;
            };
            let result = reply.map_err(canvas_error).and_then(|pixels| match &retry {
                Some(plan) => {
                    let image = ImageData::new_with_js_u8_clamped_array_and_sh(
                        &pixels,
                        plan.extent.width,
                        plan.extent.height,
                    )
                    .map_err(canvas_error)?;
                    page.canvas.show(&image)
                }
                None => Ok(()),
            });
            if let Err(error) = result {
                page.worker.replace(Raster::OnPage);
                warn(&js_error(error));
                if let Some(plan) = retry {
                    let replay = page.local.borrow_mut().execute(&plan, &inputs);
                    if let Err(error) = replay.and_then(|_| page.show(inputs.surface)) {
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
    Local,
    InFlight,
}

pub(super) struct Software {
    capabilities: GpuCapabilities,
    page: Rc<Page>,
    uploads: UploadBatch,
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

    pub(super) fn into_backend(self) -> Software {
        let capabilities = self.local.borrow().capabilities().clone();
        Software {
            capabilities,
            page: Rc::new(self),
            uploads: UploadBatch::default(),
            presentation: Presentation::Local,
        }
    }

    pub(super) fn completion(&self) -> Completion {
        Completion::Tracked(self.submissions.clone())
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
        if !matches!(*self.page.worker.borrow(), Raster::OnPage) {
            let local = plan
                .passes
                .iter()
                .any(|pass| matches!(pass.kind, PassKind::Custom(_)));
            let frame = (!local).then_some(plan);
            if frame.is_some() || !self.uploads.textures.is_empty() {
                let uploads = std::mem::take(&mut self.uploads);
                let packet = postcard::to_allocvec(&(uploads, frame)).map_err(|error| {
                    GpuError::DeviceFailure(format!("encode raster frame: {error}"))
                })?;
                self.page.dispatch(frame, *inputs, packet);
            }
            if !local {
                self.presentation = Presentation::InFlight;
                return Ok(FrameReport::from_plan(plan, start.elapsed()));
            }
        }
        self.presentation = Presentation::Local;
        self.page.local.borrow_mut().execute(plan, inputs)
    }

    fn present(&mut self, surface: SurfaceId, hint: PresentHint) -> Result<PresentTimes, GpuError> {
        match self.presentation {
            Presentation::Local => {
                self.page.show(surface)?;
                self.page.local.borrow_mut().present(surface, hint)
            }
            Presentation::InFlight => Ok(PresentTimes::default()),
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
