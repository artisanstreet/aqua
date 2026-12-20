#![cfg(target_arch = "wasm32")]

mod frame;
mod packing;
mod pipelines;
mod readback;

use std::collections::HashMap;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use aqua_graph::{Extent, FramePlan, TextureFormat, TextureHandle};
use aqua_protocol::{
    FeatureTier, Features, FrameInputs, FrameReport, GpuBackend, GpuCapabilities, GpuError,
    GpuReadback, PresentHint, PresentTimes, RecoveryReport, SurfaceId, SurfacePixels,
    SurfaceTarget, TextureOp, UploadBatch,
};
use web_sys::HtmlCanvasElement;
use web_time::Instant;

use crate::pipelines::Pipelines;

struct Image {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    format: wgpu::TextureFormat,
    extent: Extent,
}

impl Image {
    fn new(device: &wgpu::Device, extent: Extent, format: wgpu::TextureFormat) -> Self {
        let usage = wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT;
        let usage = match format {
            wgpu::TextureFormat::Rgba16Float => usage | wgpu::TextureUsages::STORAGE_BINDING,
            _ => usage,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: size(extent),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        Self {
            texture,
            view,
            format,
            extent,
        }
    }
}

fn size(extent: Extent) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: extent.width,
        height: extent.height,
        depth_or_array_layers: 1,
    }
}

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

pub struct WebGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    capabilities: GpuCapabilities,
    lost: Arc<AtomicBool>,
    canvas: wgpu::Surface<'static>,
    canvas_id: Option<SurfaceId>,
    config: wgpu::SurfaceConfiguration,
    surfaces: HashMap<SurfaceId, Image>,
    textures: HashMap<TextureHandle, Image>,
    next_surface: u32,
    pipelines: Pipelines,
    dummy: Image,
}

impl WebGpu {
    pub async fn new(canvas: HtmlCanvasElement) -> Result<Self, GpuError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::BROWSER_WEBGPU,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .map_err(failure)?;
        let required_features = adapter.features() & wgpu::Features::DUAL_SOURCE_BLENDING;
        let required_limits = wgpu::Limits::default().using_resolution(adapter.limits());
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Aqua WebGPU"),
                required_features,
                required_limits,
                ..Default::default()
            })
            .await
            .map_err(failure)?;
        let canvas = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
            .map_err(failure)?;
        let lost = Arc::new(AtomicBool::new(false));
        device.set_device_lost_callback({
            let lost = Arc::clone(&lost);
            move |_, _| lost.store(true, Ordering::Release)
        });
        let config = canvas
            .get_default_config(&adapter, 1, 1)
            .ok_or_else(|| failure("no compatible canvas format"))?;
        let capabilities = GpuCapabilities {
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
        };
        let dummy = Image::new(&device, Extent::new(1, 1), wgpu::TextureFormat::Rgba8Unorm);
        let pipelines = Pipelines::new(&device);
        Ok(Self {
            device,
            queue,
            capabilities,
            lost,
            canvas,
            canvas_id: None,
            config,
            surfaces: HashMap::new(),
            textures: HashMap::new(),
            next_surface: 1,
            pipelines,
            dummy,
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
        match self.lost.load(Ordering::Acquire) {
            true => Err(failure("WebGPU device lost")),
            false => Ok(()),
        }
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
            return Err(failure("invalid WebGPU surface extent"));
        }
        let id = SurfaceId(self.next_surface);
        self.next_surface = self
            .next_surface
            .checked_add(1)
            .expect("invariant: surface id space");
        self.surfaces.insert(
            id,
            Image::new(&self.device, extent, wgpu::TextureFormat::Rgba8Unorm),
        );
        Ok(id)
    }

    fn resize_surface(&mut self, id: SurfaceId, extent: Extent) -> Result<(), GpuError> {
        self.healthy()?;
        if !self.check_extent(extent) {
            return Err(failure("invalid WebGPU surface extent"));
        }
        let image = self
            .surfaces
            .get_mut(&id)
            .ok_or(GpuError::UnknownSurface(id))?;
        if image.extent != extent {
            *image = Image::new(&self.device, extent, image.format);
            if self.canvas_id == Some(id) {
                self.configure(extent);
            }
        }
        Ok(())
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
        self.healthy()?;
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

    fn execute(&mut self, plan: &FramePlan, inputs: &FrameInputs) -> Result<FrameReport, GpuError> {
        self.healthy()?;
        aqua_graph::validate(plan)?;
        if plan
            .textures
            .iter()
            .any(|texture| !self.check_extent(texture.extent))
        {
            return Err(failure("invalid WebGPU transient texture extent"));
        }
        let surface = self
            .surfaces
            .get(&inputs.surface)
            .ok_or(GpuError::UnknownSurface(inputs.surface))?;
        if plan.extent != surface.extent {
            return Err(GpuError::ExtentMismatch {
                plan: plan.extent,
                surface: surface.extent,
            });
        }
        let started = Instant::now();
        let mut encoder = self.device.create_command_encoder(&Default::default());
        frame::encode(
            &self.device,
            &mut self.pipelines,
            &mut encoder,
            surface,
            &self.textures,
            &self.dummy,
            plan,
        )?;
        self.queue.submit([encoder.finish()]);
        Ok(FrameReport::from_plan(plan, started.elapsed()))
    }

    fn present(&mut self, id: SurfaceId, _hint: PresentHint) -> Result<PresentTimes, GpuError> {
        self.healthy()?;
        let surface = self.surfaces.get(&id).ok_or(GpuError::UnknownSurface(id))?;
        if self.canvas_id == Some(id) {
            let acquired = match self.canvas.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(texture)
                | wgpu::CurrentSurfaceTexture::Suboptimal(texture) => texture,
                status => return Err(failure(format!("acquire WebGPU canvas: {status:?}"))),
            };
            let view = acquired.texture.create_view(&Default::default());
            let mut encoder = self.device.create_command_encoder(&Default::default());
            frame::blit(
                &self.device,
                &mut self.pipelines,
                &mut encoder,
                surface,
                &view,
                self.config.format,
            );
            self.queue.submit([encoder.finish()]);
            acquired.present();
        }
        Ok(PresentTimes::default())
    }

    fn recover(&mut self) -> Result<RecoveryReport, GpuError> {
        self.healthy()?;
        Ok(RecoveryReport {
            rebuilt_surfaces: 0,
        })
    }
}

fn copy(texture: &wgpu::Texture, origin: [u32; 2]) -> wgpu::TexelCopyTextureInfo<'_> {
    wgpu::TexelCopyTextureInfo {
        texture,
        mip_level: 0,
        origin: wgpu::Origin3d {
            x: origin[0],
            y: origin[1],
            z: 0,
        },
        aspect: wgpu::TextureAspect::All,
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
