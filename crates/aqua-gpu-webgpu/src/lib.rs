#![cfg(target_arch = "wasm32")]

mod binding;
mod drive;
mod frame;
mod image;
mod link;
mod packing;
mod pipelines;
mod pool;
mod readback;
mod stream;
mod submissions;
mod surface;

use std::collections::HashMap;
use std::sync::Arc;

use aqua_core::Rect;

use aqua_graph::{Extent, FramePlan, TextureFormat, TextureHandle};
use aqua_protocol::{
    FeatureTier, Features, FrameInputs, FrameReport, GpuBackend, GpuCapabilities, GpuError,
    GpuReadback, PresentHint, PresentTimes, RecoveryReport, SurfaceId, SurfacePixels,
    SurfaceTarget, TextureOp, UploadBatch,
};
use wasm_bindgen::JsCast;
use web_sys::HtmlCanvasElement;
use web_time::Instant;

use crate::frame::{Encoder, Gpu};
use crate::image::{copy, size, Image};
use crate::link::{Acquired, Events, Link, Operation, Replacement, Shared};
use crate::surface::{Paint, Repaint, Retained, Surface, Unpresented};

pub use crate::link::DeviceEvent;
pub use crate::submissions::{SubmissionWaker, Submissions};

fn format(format: TextureFormat) -> wgpu::TextureFormat {
    match format {
        TextureFormat::Rgba16Float => wgpu::TextureFormat::Rgba16Float,
        TextureFormat::Rgba32Float => wgpu::TextureFormat::Rgba32Float,
        TextureFormat::Rgba8Unorm => wgpu::TextureFormat::Rgba8Unorm,
        TextureFormat::Bgra8Unorm => wgpu::TextureFormat::Bgra8Unorm,
        TextureFormat::R8Unorm => wgpu::TextureFormat::R8Unorm,
    }
}

fn failure(error: impl std::fmt::Display) -> GpuError {
    GpuError::DeviceFailure(error.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blending {
    DualSourceWhereAvailable,
    SingleSource,
}

pub struct WebGpu {
    shared: Shared,
    events: Events,
    device: link::OwnedDevice,
    queue: wgpu::Queue,
    api: Api,
    capabilities: GpuCapabilities,
    canvas: wgpu::Surface<'static>,
    canvas_id: Option<SurfaceId>,
    config: wgpu::SurfaceConfiguration,
    unpresented: Unpresented,
    surfaces: HashMap<SurfaceId, Surface>,
    textures: HashMap<TextureHandle, Image>,
    next_surface: u32,
    encoder: Encoder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Api {
    WebGpu,
    WebGl2,
}

impl Api {
    fn of(adapter: &wgpu::Adapter) -> Self {
        match adapter.get_info().backend {
            wgpu::Backend::Gl => Self::WebGl2,
            _ => Self::WebGpu,
        }
    }
}

fn describe(adapter: &wgpu::Adapter, device: &wgpu::Device) -> GpuCapabilities {
    let info = adapter.get_info();
    let backend = match Api::of(adapter) {
        Api::WebGl2 => String::from("WebGL2"),
        Api::WebGpu => String::from("WebGPU"),
    };
    let compute = adapter
        .get_downlevel_capabilities()
        .flags
        .contains(wgpu::DownlevelFlags::COMPUTE_SHADERS);
    GpuCapabilities {
        backend,
        adapter: info.name,
        tier: FeatureTier::Baseline,
        max_texture_extent: device.limits().max_texture_dimension_2d,
        heap_alignment: 256,
        features: Features {
            compute,
            custom_passes: true,
            color_matrix: true,
            window_surfaces: true,
            ..Default::default()
        },
    }
}

#[derive(Debug)]
struct WebDisplay;

impl wgpu::rwh::HasDisplayHandle for WebDisplay {
    fn display_handle(&self) -> Result<wgpu::rwh::DisplayHandle<'_>, wgpu::rwh::HandleError> {
        Ok(wgpu::rwh::DisplayHandle::web())
    }
}

fn instance(backends: wgpu::Backends) -> wgpu::Instance {
    wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends,
        ..wgpu::InstanceDescriptor::new_with_display_handle(Box::new(WebDisplay))
    })
}

fn webgl2_available(canvas: &HtmlCanvasElement) -> bool {
    let Some(document) = canvas.owner_document() else {
        return false;
    };
    let Ok(probe) = document.create_element("canvas") else {
        return false;
    };
    let Ok(probe) = probe.dyn_into::<HtmlCanvasElement>() else {
        return false;
    };
    probe.get_context("webgl2").ok().flatten().is_some()
}

async fn open_webgpu(
    canvas: &HtmlCanvasElement,
    blending: Blending,
) -> Result<(wgpu::Instance, wgpu::Surface<'static>, Acquired), GpuError> {
    let instance = instance(wgpu::Backends::BROWSER_WEBGPU);
    let acquired = link::acquire(&instance, blending, None).await?;
    let surface = instance
        .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
        .map_err(|error| failure(format!("create the WebGPU canvas surface: {error}")))?;
    Ok((instance, surface, acquired))
}

async fn open_webgl2(
    canvas: &HtmlCanvasElement,
    blending: Blending,
) -> Result<(wgpu::Instance, wgpu::Surface<'static>, Acquired), GpuError> {
    if !webgl2_available(canvas) {
        return Err(failure("WebGL2 is unavailable in this browser"));
    }
    let instance = instance(wgpu::Backends::GL);
    let surface = instance
        .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
        .map_err(|error| failure(format!("create the WebGL2 canvas surface: {error}")))?;
    let acquired = link::acquire(&instance, blending, Some(&surface)).await?;
    Ok((instance, surface, acquired))
}

impl WebGpu {
    pub async fn new(canvas: HtmlCanvasElement) -> Result<Self, GpuError> {
        Self::with_blending(canvas, Blending::DualSourceWhereAvailable).await
    }

    pub async fn with_blending(
        canvas: HtmlCanvasElement,
        blending: Blending,
    ) -> Result<Self, GpuError> {
        let (
            instance,
            canvas,
            Acquired {
                adapter,
                device,
                queue,
            },
        ) = match open_webgpu(&canvas, blending).await {
            Ok(opened) => opened,
            Err(_) => open_webgl2(&canvas, blending).await?,
        };
        let config = canvas
            .get_default_config(&adapter, 1, 1)
            .ok_or_else(|| failure("the browser canvas offers no compatible format"))?;
        let offered = canvas.get_capabilities(&adapter);
        let encoded = config.format.remove_srgb_suffix();
        if !offered.formats.contains(&encoded) {
            return Err(failure(format!(
                "the browser canvas offers no {encoded:?} format for Aqua's encoded colors"
            )));
        }
        let desired = wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST;
        let config = wgpu::SurfaceConfiguration {
            format: encoded,
            usage: (offered.usages & desired) | wgpu::TextureUsages::RENDER_ATTACHMENT,
            ..config
        };
        let (shared, events) = Shared::new(instance, blending);
        shared.watch(&device);
        Ok(Self {
            shared,
            events,
            api: Api::of(&adapter),
            capabilities: describe(&adapter, &device),
            encoder: Encoder::new(&device),
            device,
            queue,
            canvas,
            canvas_id: None,
            config,
            unpresented: Unpresented::Nothing,
            surfaces: HashMap::new(),
            textures: HashMap::new(),
            next_surface: 1,
        })
    }

    pub fn attach_canvas(&mut self, extent: Extent) -> Result<SurfaceId, GpuError> {
        if self.canvas_id.is_some() {
            return Err(GpuError::Unsupported("a second canvas surface"));
        }
        let id = self.insert_surface(extent, self.config.format)?;
        self.canvas_id = Some(id);
        self.configure(extent);
        Ok(id)
    }

    pub fn repaint_bounds(&self, surface: SurfaceId, damage: &[Rect]) -> Option<Rect> {
        let entry = self.surfaces.get(&surface)?;
        surface::bounds(damage, entry.retained, entry.image.extent)
    }

    pub fn epoch(&self) -> u64 {
        self.shared.epoch()
    }

    pub fn paint_layer(
        &mut self,
        canvas: &HtmlCanvasElement,
        plan: &FramePlan,
    ) -> Result<(), GpuError> {
        if !self.check_extent(plan.extent) {
            return Err(GpuError::Unsupported(
                "browser layer outside the device's texture limits",
            ));
        }
        self.scoped(Operation::PaintLayer, |gpu| {
            let surface = gpu
                .shared
                .instance
                .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
                .map_err(failure)?;
            let config = wgpu::SurfaceConfiguration {
                alpha_mode: wgpu::CompositeAlphaMode::PreMultiplied,
                width: plan.extent.width,
                height: plan.extent.height,
                ..gpu.config.clone()
            };
            surface.configure(&gpu.device, &config);
            let texture = match surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(texture)
                | wgpu::CurrentSurfaceTexture::Suboptimal(texture) => texture,
                status => return Err(failure(format!("acquire an animated canvas: {status:?}"))),
            };
            let target = Image::wrap(texture.texture.clone(), plan.extent);
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            let layers = gpu.encoder.encode(
                Gpu {
                    device: &gpu.device,
                    queue: &gpu.queue,
                },
                &mut encoder,
                &target,
                &gpu.textures,
                plan,
                None,
            )?;
            gpu.queue.submit([encoder.finish()]);
            gpu.encoder.layers.finish(layers);
            texture.present();
            gpu.track_submission();
            Ok(())
        })
    }

    pub fn execute_damaged(
        &mut self,
        plan: &FramePlan,
        inputs: &FrameInputs,
        damage: &[Rect],
    ) -> Result<FrameReport, GpuError> {
        self.run(plan, inputs, Paint::Damaged(damage))
    }

    pub fn release_idle(&mut self) {
        self.encoder.release_idle(&self.device);
    }

    pub fn maintain(&mut self) {
        self.encoder.maintain();
    }

    pub fn service_budget(&mut self) -> bool {
        let pressure = self.encoder.pooled_bytes() > self.device.limits().max_buffer_size;
        if pressure {
            self.release_idle();
        }
        pressure
    }

    pub fn submissions(&self) -> Arc<Submissions> {
        Arc::clone(&self.shared.submissions)
    }

    pub async fn device_event(&self) -> DeviceEvent {
        self.events
            .recv()
            .await
            .expect("invariant: the backend holds the sender of its own device events")
    }

    pub fn inject_device_loss(&self) {
        self.device.destroy();
    }

    fn configure(&mut self, extent: Extent) {
        self.unpresented = Unpresented::Nothing;
        self.config.width = extent.width;
        self.config.height = extent.height;
        self.canvas.configure(&self.device, &self.config);
    }

    fn check_extent(&self, extent: Extent) -> bool {
        !extent.is_empty()
            && extent.width <= self.capabilities.max_texture_extent
            && extent.height <= self.capabilities.max_texture_extent
    }

    fn healthy(&self) -> Result<(), GpuError> {
        self.shared.check()
    }

    fn scoped<T>(
        &mut self,
        operation: Operation,
        work: impl FnOnce(&mut Self) -> Result<T, GpuError>,
    ) -> Result<T, GpuError> {
        self.healthy()?;
        let scope = self.shared.scope(&self.device);
        let outcome = work(self);
        self.shared.close(scope, operation);
        outcome
    }

    fn adopt(&mut self, acquired: Acquired) {
        let Acquired {
            adapter,
            device,
            queue,
        } = acquired;
        self.shared.watch(&device);
        self.api = Api::of(&adapter);
        self.capabilities = describe(&adapter, &device);
        self.device = device;
        self.queue = queue;
    }

    fn rebuild(&mut self) -> Result<RecoveryReport, GpuError> {
        self.shared.renew();
        self.shared.submissions.abandon();
        self.scoped(Operation::Recover, |gpu| {
            gpu.encoder = Encoder::new(&gpu.device);
            gpu.textures.clear();
            gpu.unpresented = Unpresented::Nothing;
            for entry in gpu.surfaces.values_mut() {
                *entry = Surface::new(&gpu.device, entry.image.extent, entry.image.format);
            }
            if let Some(extent) = gpu
                .canvas_id
                .and_then(|id| gpu.surfaces.get(&id))
                .map(|entry| entry.image.extent)
            {
                gpu.configure(extent);
            }
            Ok(RecoveryReport {
                rebuilt_surfaces: u32::try_from(gpu.surfaces.len())
                    .expect("invariant: surface ids are u32, so their count fits"),
            })
        })
    }
}

impl Drop for WebGpu {
    fn drop(&mut self) {
        self.shared.retire();
    }
}

impl GpuBackend for WebGpu {
    type Error = GpuError;

    fn capabilities(&self) -> &GpuCapabilities {
        &self.capabilities
    }

    fn create_surface(&mut self, target: SurfaceTarget) -> Result<SurfaceId, GpuError> {
        self.healthy()?;
        let SurfaceTarget::Offscreen(extent) = target else {
            return Err(GpuError::Unsupported("native window handle in the browser"));
        };
        self.insert_surface(extent, wgpu::TextureFormat::Rgba8Unorm)
    }

    fn resize_surface(&mut self, id: SurfaceId, extent: Extent) -> Result<(), GpuError> {
        self.resize(id, extent)
    }

    fn destroy_surface(&mut self, id: SurfaceId) -> Result<(), GpuError> {
        self.surfaces
            .remove(&id)
            .ok_or(GpuError::UnknownSurface(id))?;
        if self.canvas_id == Some(id) {
            self.canvas_id = None;
            self.unpresented = Unpresented::Nothing;
        }
        Ok(())
    }

    fn upload(&mut self, batch: UploadBatch) -> Result<(), GpuError> {
        self.scoped(Operation::Upload, |gpu| gpu.apply(batch))
    }

    fn execute(&mut self, plan: &FramePlan, inputs: &FrameInputs) -> Result<FrameReport, GpuError> {
        self.run(plan, inputs, Paint::Everything)
    }

    fn present(&mut self, id: SurfaceId, _hint: PresentHint) -> Result<PresentTimes, GpuError> {
        self.scoped(Operation::Present(id), |gpu| gpu.show(id))
    }

    fn recover(&mut self) -> Result<RecoveryReport, GpuError> {
        match self.shared.take() {
            Link::Healthy | Link::Faulted(_) => self.rebuild(),
            Link::Lost {
                replacement: Replacement::Ready(acquired),
                ..
            } => {
                self.adopt(*acquired);
                self.rebuild()
            }
            Link::Lost {
                detail,
                replacement: Replacement::Pending,
            } => {
                let error = failure(format!(
                    "WebGPU device lost ({detail}); its replacement is still being requested"
                ));
                self.shared.restore(Link::Lost {
                    detail,
                    replacement: Replacement::Pending,
                });
                Err(error)
            }
            Link::Lost {
                detail,
                replacement: Replacement::Failed(cause),
            } => {
                self.shared.restore(Link::Lost {
                    detail: detail.clone(),
                    replacement: Replacement::Pending,
                });
                self.shared.reacquire();
                Err(failure(format!(
                    "WebGPU device lost ({detail}); requesting a replacement failed, retrying: {cause}"
                )))
            }
        }
    }
}

impl WebGpu {
    fn insert_surface(
        &mut self,
        extent: Extent,
        format: wgpu::TextureFormat,
    ) -> Result<SurfaceId, GpuError> {
        self.healthy()?;
        if !self.check_extent(extent) {
            return Err(GpuError::Unsupported(
                "a WebGPU surface that is empty or beyond the device's texture limit",
            ));
        }
        let id = SurfaceId(self.next_surface);
        self.next_surface = self
            .next_surface
            .checked_add(1)
            .expect("invariant: surface id space");
        self.scoped(Operation::CreateSurface, |gpu| {
            let entry = Surface::new(&gpu.device, extent, format);
            gpu.surfaces.insert(id, entry);
            Ok(id)
        })
    }

    fn resize(&mut self, id: SurfaceId, extent: Extent) -> Result<(), GpuError> {
        self.healthy()?;
        if !self.check_extent(extent) {
            return Err(failure(format!(
                "resize surface {} to {}x{}, beyond the device's texture limit of {}",
                id.0, extent.width, extent.height, self.capabilities.max_texture_extent
            )));
        }
        let current = &self
            .surfaces
            .get(&id)
            .ok_or(GpuError::UnknownSurface(id))?
            .image;
        if current.extent == extent {
            return Ok(());
        }
        let format = current.format;
        self.scoped(Operation::ResizeSurface(id), |gpu| {
            gpu.surfaces
                .insert(id, Surface::new(&gpu.device, extent, format));
            if gpu.canvas_id == Some(id) {
                gpu.configure(extent);
            }
            Ok(())
        })
    }

    fn run(
        &mut self,
        plan: &FramePlan,
        inputs: &FrameInputs,
        paint: Paint<'_>,
    ) -> Result<FrameReport, GpuError> {
        self.healthy()?;
        aqua_graph::validate(plan)?;
        if plan
            .textures
            .iter()
            .any(|texture| !self.check_extent(texture.extent))
        {
            return Err(GpuError::Unsupported(
                "a transient texture that is empty or beyond the device's texture limit",
            ));
        }
        self.scoped(Operation::Execute(inputs.surface), |gpu| {
            gpu.encode(plan, inputs.surface, paint)
        })
    }

    fn apply(&mut self, batch: UploadBatch) -> Result<(), GpuError> {
        for upload in batch.textures {
            let handle = upload.handle;
            self.encoder.layers.invalidate(handle);
            match upload.op {
                TextureOp::Create {
                    extent,
                    format: texture_format,
                } => {
                    if !self.check_extent(extent) {
                        return Err(GpuError::UploadRejected(handle));
                    }
                    self.textures.insert(
                        handle,
                        Image::new(&self.device, extent, format(texture_format)),
                    );
                }
                TextureOp::Write { region, data } => {
                    let image = self
                        .textures
                        .get(&handle)
                        .ok_or(GpuError::UnknownTexture(handle))?;
                    if region.extent.is_empty()
                        || region.extent.width > image.extent.width.saturating_sub(region.x)
                        || region.extent.height > image.extent.height.saturating_sub(region.y)
                    {
                        return Err(GpuError::UploadRejected(handle));
                    }
                    let row_bytes = region.extent.width
                        * image
                            .format
                            .block_copy_size(None)
                            .expect("invariant: Aqua uses uncompressed color textures");
                    if u64::from(row_bytes) * u64::from(region.extent.height) != data.len() as u64 {
                        return Err(GpuError::UploadRejected(handle));
                    }
                    self.queue.write_texture(
                        copy(&image.texture, [region.x, region.y]),
                        &data,
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(row_bytes),
                            rows_per_image: Some(region.extent.height),
                        },
                        size(region.extent),
                    );
                }
                TextureOp::Release => {
                    self.textures.remove(&handle);
                }
            }
        }
        Ok(())
    }

    fn encode(
        &mut self,
        plan: &FramePlan,
        id: SurfaceId,
        paint: Paint<'_>,
    ) -> Result<FrameReport, GpuError> {
        let entry = self.surfaces.get(&id).ok_or(GpuError::UnknownSurface(id))?;
        let extent = entry.image.extent;
        if plan.extent != extent {
            return Err(GpuError::ExtentMismatch {
                plan: plan.extent,
                surface: extent,
            });
        }
        let retained = entry.retained;
        let image = entry.image.clone();
        let started = Instant::now();
        let repaint = Repaint::plan(paint, retained, plan);
        let canvas = self.canvas_id == Some(id);
        if canvas {
            self.unpresented = Unpresented::Nothing;
        }
        let mut report = FrameReport::from_plan(plan, std::time::Duration::ZERO);
        if repaint != Repaint::Nothing {
            let output = canvas.then(|| self.acquire(id)).transpose()?;
            let (target, retained) = match (&output, paint) {
                (Some(texture), Paint::Everything)
                    if self
                        .config
                        .usage
                        .contains(wgpu::TextureUsages::TEXTURE_BINDING) =>
                {
                    (
                        Image::wrap(texture.texture.clone(), extent),
                        Retained::Stale,
                    )
                }
                _ => (image, Retained::Current),
            };
            let mut encoder = self.device.create_command_encoder(&Default::default());
            let layers = self.encoder.encode(
                Gpu {
                    device: &self.device,
                    queue: &self.queue,
                },
                &mut encoder,
                &target,
                &self.textures,
                plan,
                repaint.scissor(),
            )?;
            if let Some(texture) = output {
                if retained == Retained::Current {
                    if self.config.usage.contains(wgpu::TextureUsages::COPY_DST) {
                        encoder.copy_texture_to_texture(
                            copy(&target.texture, [0, 0]),
                            copy(&texture.texture, [0, 0]),
                            size(extent),
                        );
                    } else {
                        let finished = std::mem::replace(
                            &mut encoder,
                            self.device.create_command_encoder(&Default::default()),
                        );
                        self.queue.submit([finished.finish()]);
                        let destination = Image::wrap(texture.texture.clone(), extent);
                        self.encoder.blit(
                            Gpu {
                                device: &self.device,
                                queue: &self.queue,
                            },
                            &mut encoder,
                            &target,
                            &destination,
                        );
                    }
                }
                self.unpresented = Unpresented::InCanvas(texture);
            }
            self.queue.submit([encoder.finish()]);
            report.passes -= layers.skipped_passes();
            report.instances -= layers.skipped_instances();
            self.encoder.layers.finish(layers);
            self.surfaces
                .get_mut(&id)
                .expect("invariant: the surface being encoded stays registered")
                .retained = retained;
        } else {
            report.passes = 0;
            report.instances = 0;
        }
        Ok(FrameReport {
            cpu_time: started.elapsed(),
            gpu_time: self.shared.submissions.latency(),
            ..report
        })
    }

    pub fn paints_layers(&self) -> bool {
        self.api == Api::WebGpu
    }

    fn drive_callbacks(&self) {
        match self.api {
            Api::WebGpu => {}
            Api::WebGl2 => drive::until_idle(self.device.clone()),
        }
    }

    fn track_submission(&self) {
        let ticket = self.shared.submissions.begin();
        let submissions = Arc::clone(&self.shared.submissions);
        let submitted = Instant::now();
        self.queue
            .on_submitted_work_done(move || submissions.finish(ticket, submitted.elapsed()));
        self.drive_callbacks();
    }

    fn acquire(&self, id: SurfaceId) -> Result<wgpu::SurfaceTexture, GpuError> {
        match self.canvas.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture)
            | wgpu::CurrentSurfaceTexture::Suboptimal(texture) => Ok(texture),
            status => Err(failure(format!(
                "acquire the WebGPU canvas texture for surface {}: {status:?}",
                id.0
            ))),
        }
    }

    fn show(&mut self, id: SurfaceId) -> Result<PresentTimes, GpuError> {
        self.surfaces.get(&id).ok_or(GpuError::UnknownSurface(id))?;
        if self.canvas_id != Some(id) {
            return Ok(PresentTimes::default());
        }
        match std::mem::replace(&mut self.unpresented, Unpresented::Nothing) {
            Unpresented::Nothing => {}
            Unpresented::InCanvas(texture) => {
                texture.present();
                self.track_submission();
            }
        }
        Ok(PresentTimes::default())
    }
}

impl GpuReadback for WebGpu {
    fn read_surface(&mut self, surface: SurfaceId) -> Result<SurfacePixels, GpuError> {
        self.surfaces
            .get(&surface)
            .ok_or(GpuError::UnknownSurface(surface))?;
        Err(GpuError::Unsupported(
            "blocking readback in the browser; await WebGpu::read_pixels instead",
        ))
    }
}
