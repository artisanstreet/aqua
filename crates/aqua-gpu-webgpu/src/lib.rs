#![cfg(target_arch = "wasm32")]

mod binding;
mod frame;
mod image;
mod link;
mod packing;
mod pipelines;
mod pool;
mod readback;
mod stream;

use std::collections::HashMap;

use aqua_graph::{Extent, FramePlan, TextureFormat, TextureHandle};
use aqua_protocol::{
    FeatureTier, Features, FrameInputs, FrameReport, GpuBackend, GpuCapabilities, GpuError,
    GpuReadback, PresentHint, PresentTimes, RecoveryReport, SurfaceId, SurfacePixels,
    SurfaceTarget, TextureOp, UploadBatch,
};
use web_sys::HtmlCanvasElement;
use web_time::Instant;

use crate::frame::Encoder;
use crate::link::{Acquired, Events, Link, Operation, Replacement, Shared};

use crate::image::{copy, size, Image};
pub use crate::link::DeviceEvent;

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
    device: wgpu::Device,
    queue: wgpu::Queue,
    capabilities: GpuCapabilities,
    canvas: wgpu::Surface<'static>,
    canvas_id: Option<SurfaceId>,
    config: wgpu::SurfaceConfiguration,
    surfaces: HashMap<SurfaceId, Image>,
    textures: HashMap<TextureHandle, Image>,
    next_surface: u32,
    encoder: Encoder,
}

fn describe(adapter: &wgpu::Adapter, device: &wgpu::Device) -> GpuCapabilities {
    GpuCapabilities {
        backend: String::from("WebGPU"),
        adapter: adapter.get_info().name,
        tier: FeatureTier::Baseline,
        max_texture_extent: device.limits().max_texture_dimension_2d,
        heap_alignment: 256,
        features: Features {
            compute: true,
            custom_passes: true,
            color_matrix: true,
            window_surfaces: true,
            ..Default::default()
        },
    }
}

impl WebGpu {
    pub async fn new(canvas: HtmlCanvasElement) -> Result<Self, GpuError> {
        Self::with_blending(canvas, Blending::DualSourceWhereAvailable).await
    }

    pub async fn with_blending(
        canvas: HtmlCanvasElement,
        blending: Blending,
    ) -> Result<Self, GpuError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::BROWSER_WEBGPU,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let Acquired {
            adapter,
            device,
            queue,
        } = link::acquire(&instance, blending).await?;
        let canvas = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
            .map_err(|error| failure(format!("create the WebGPU canvas surface: {error}")))?;
        let config = canvas
            .get_default_config(&adapter, 1, 1)
            .ok_or_else(|| failure("the WebGPU canvas offers no compatible format"))?;
        let (shared, events) = Shared::new(instance, blending);
        shared.watch(&device);
        Ok(Self {
            shared,
            events,
            capabilities: describe(&adapter, &device),
            encoder: Encoder::new(&device),
            device,
            queue,
            canvas,
            canvas_id: None,
            config,
            surfaces: HashMap::new(),
            textures: HashMap::new(),
            next_surface: 1,
        })
    }

    pub fn attach_canvas(&mut self, extent: Extent) -> Result<SurfaceId, GpuError> {
        if self.canvas_id.is_some() {
            return Err(GpuError::Unsupported("a second canvas surface"));
        }
        let id = self.create_surface(SurfaceTarget::Offscreen(extent))?;
        self.canvas_id = Some(id);
        self.configure(extent);
        Ok(id)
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
        self.capabilities = describe(&adapter, &device);
        self.device = device;
        self.queue = queue;
    }

    fn rebuild(&mut self) -> Result<RecoveryReport, GpuError> {
        self.shared.renew();
        self.scoped(Operation::Recover, |gpu| {
            gpu.encoder = Encoder::new(&gpu.device);
            gpu.textures.clear();
            for image in gpu.surfaces.values_mut() {
                *image = Image::new(&gpu.device, image.extent, image.format);
            }
            if let Some(extent) = gpu
                .canvas_id
                .and_then(|id| gpu.surfaces.get(&id))
                .map(|image| image.extent)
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
            let image = Image::new(&gpu.device, extent, wgpu::TextureFormat::Rgba8Unorm);
            gpu.surfaces.insert(id, image);
            Ok(id)
        })
    }

    fn resize_surface(&mut self, id: SurfaceId, extent: Extent) -> Result<(), GpuError> {
        self.healthy()?;
        if !self.check_extent(extent) {
            return Err(failure(format!(
                "resize surface {} to {}x{}, beyond the device's texture limit of {}",
                id.0, extent.width, extent.height, self.capabilities.max_texture_extent
            )));
        }
        let current = self.surfaces.get(&id).ok_or(GpuError::UnknownSurface(id))?;
        if current.extent == extent {
            return Ok(());
        }
        let format = current.format;
        self.scoped(Operation::ResizeSurface(id), |gpu| {
            gpu.surfaces
                .insert(id, Image::new(&gpu.device, extent, format));
            if gpu.canvas_id == Some(id) {
                gpu.configure(extent);
            }
            Ok(())
        })
    }

    fn destroy_surface(&mut self, id: SurfaceId) -> Result<(), GpuError> {
        self.surfaces
            .remove(&id)
            .ok_or(GpuError::UnknownSurface(id))?;
        if self.canvas_id == Some(id) {
            self.canvas_id = None;
        }
        Ok(())
    }

    fn upload(&mut self, batch: UploadBatch) -> Result<(), GpuError> {
        self.scoped(Operation::Upload, |gpu| gpu.apply(batch))
    }

    fn execute(&mut self, plan: &FramePlan, inputs: &FrameInputs) -> Result<FrameReport, GpuError> {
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
            gpu.encode(plan, inputs.surface)
        })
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
    fn apply(&mut self, batch: UploadBatch) -> Result<(), GpuError> {
        for upload in batch.textures {
            let handle = upload.handle;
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

    fn encode(&mut self, plan: &FramePlan, id: SurfaceId) -> Result<FrameReport, GpuError> {
        let surface = self.surfaces.get(&id).ok_or(GpuError::UnknownSurface(id))?;
        if plan.extent != surface.extent {
            return Err(GpuError::ExtentMismatch {
                plan: plan.extent,
                surface: surface.extent,
            });
        }
        let started = Instant::now();
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.encoder.encode(
            &self.device,
            &self.queue,
            &mut encoder,
            surface,
            &self.textures,
            plan,
        )?;
        self.queue.submit([encoder.finish()]);
        Ok(FrameReport::from_plan(plan, started.elapsed()))
    }

    fn show(&mut self, id: SurfaceId) -> Result<PresentTimes, GpuError> {
        let surface = self.surfaces.get(&id).ok_or(GpuError::UnknownSurface(id))?;
        if self.canvas_id == Some(id) {
            let acquired = match self.canvas.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(texture)
                | wgpu::CurrentSurfaceTexture::Suboptimal(texture) => texture,
                status => {
                    return Err(failure(format!(
                        "acquire the WebGPU canvas texture for surface {}: {status:?}",
                        id.0
                    )))
                }
            };
            let output = Image::wrap(acquired.texture.clone(), surface.extent);
            let mut encoder = self.device.create_command_encoder(&Default::default());
            self.encoder
                .blit(&self.device, &self.queue, &mut encoder, surface, &output);
            self.queue.submit([encoder.finish()]);
            acquired.present();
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
