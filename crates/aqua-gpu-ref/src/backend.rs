use std::collections::HashMap;
use web_time::Instant;

use aqua_graph::{validate, Extent, FramePlan, LayerCache, TransientId};
use aqua_protocol::{
    FeatureTier, Features, FrameInputs, FrameReport, GpuBackend, GpuCapabilities, GpuError,
    GpuReadback, PresentHint, PresentTimes, RecoveryReport, SurfaceId, SurfacePixels,
    SurfaceTarget, TextureOp, UploadBatch,
};

use crate::frame::Frame;
use crate::kernels::Kernels;
use crate::raster::{to_rgba8, Layer};
use crate::sprites::{TextureError, Textures};

type Presenter = Box<dyn FnMut(&Layer) -> Result<(), GpuError> + Send + Sync>;

struct Surface {
    extent: Extent,
    pixels: Option<Layer>,
    presenter: Option<Presenter>,
}

pub struct RefBackend {
    capabilities: GpuCapabilities,
    surfaces: HashMap<SurfaceId, Surface>,
    textures: Textures,
    layers: LayerCache,
    retained: HashMap<TransientId, Layer>,
    kernels: Kernels,
    next_surface: u32,
}

impl Default for RefBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl RefBackend {
    pub fn new() -> Self {
        Self {
            capabilities: GpuCapabilities {
                backend: "cpu-reference".into(),
                adapter: "aqua-gpu-ref".into(),
                tier: FeatureTier::Reference,
                max_texture_extent: 16384,
                heap_alignment: 64 * 1024,
                features: Features {
                    compute: true,
                    custom_passes: true,
                    color_matrix: true,
                    enhanced_barriers: false,
                    tearing: false,
                    software: true,
                    window_surfaces: false,
                },
            },
            surfaces: HashMap::new(),
            textures: Textures::default(),
            layers: LayerCache::default(),
            retained: HashMap::new(),
            kernels: Kernels::standard(),
            next_surface: 0,
        }
    }

    pub fn create_presented_surface(
        &mut self,
        extent: Extent,
        present: impl FnMut(&Layer) -> Result<(), GpuError> + Send + Sync + 'static,
    ) -> Result<SurfaceId, GpuError> {
        let id = self.create_surface(SurfaceTarget::Offscreen(extent))?;
        self.surfaces
            .get_mut(&id)
            .expect("invariant: a new reference surface is registered")
            .presenter = Some(Box::new(present));
        Ok(id)
    }

    fn discard_layers(&mut self) {
        self.layers = LayerCache::default();
        self.retained.clear();
    }

    pub fn kernels_mut(&mut self) -> &mut Kernels {
        self.discard_layers();
        &mut self.kernels
    }

    pub fn pixels(&self, surface: SurfaceId) -> Result<(Extent, &Layer), GpuError> {
        let entry = self
            .surfaces
            .get(&surface)
            .ok_or(GpuError::UnknownSurface(surface))?;
        let pixels = entry
            .pixels
            .as_ref()
            .ok_or_else(|| GpuError::DeviceFailure("surface has no executed frame".into()))?;
        Ok((entry.extent, pixels))
    }

    pub fn textures(&self) -> &Textures {
        &self.textures
    }
}

fn texture_failure(error: TextureError) -> GpuError {
    match error {
        TextureError::UnsupportedFormat => GpuError::Unsupported("persistent texture format"),
        other => GpuError::DeviceFailure(format!("texture upload: {other:?}")),
    }
}

impl GpuBackend for RefBackend {
    type Error = GpuError;

    fn capabilities(&self) -> &GpuCapabilities {
        &self.capabilities
    }

    fn create_surface(&mut self, target: SurfaceTarget) -> Result<SurfaceId, GpuError> {
        match target {
            SurfaceTarget::Offscreen(extent) => {
                let id = SurfaceId(self.next_surface);
                self.next_surface += 1;
                self.surfaces.insert(
                    id,
                    Surface {
                        extent,
                        pixels: None,
                        presenter: None,
                    },
                );
                Ok(id)
            }
            SurfaceTarget::Window(_) | SurfaceTarget::Native(_) | SurfaceTarget::Wayland(_) => {
                Err(GpuError::Unsupported("window surfaces"))
            }
            SurfaceTarget::Metal(_) => {
                Err(GpuError::Unsupported("Metal layers need aqua-gpu-metal"))
            }
        }
    }

    fn upload(&mut self, batch: UploadBatch) -> Result<(), GpuError> {
        for upload in batch.textures {
            let handle = upload.handle;
            self.layers.invalidate(handle);
            match upload.op {
                TextureOp::Create { extent, format } => self
                    .textures
                    .create(handle, extent, format)
                    .map_err(texture_failure)?,
                TextureOp::Write { region, data } => self
                    .textures
                    .write(handle, region.x, region.y, region.extent, &data)
                    .map_err(texture_failure)?,
                TextureOp::Release => {
                    self.textures.release(handle);
                }
            }
        }
        Ok(())
    }

    fn execute(&mut self, plan: &FramePlan, inputs: &FrameInputs) -> Result<FrameReport, GpuError> {
        let started = Instant::now();
        validate(plan)?;
        let surface = self
            .surfaces
            .get_mut(&inputs.surface)
            .ok_or(GpuError::UnknownSurface(inputs.surface))?;
        if surface.extent != plan.extent {
            return Err(GpuError::ExtentMismatch {
                plan: plan.extent,
                surface: surface.extent,
            });
        }
        let layers = self.layers.begin(plan);
        let frame = Frame::new(plan, &self.textures, &self.kernels);
        surface.pixels = Some(frame.run_retained(&layers, &mut self.retained)?);
        let mut report = FrameReport::from_plan(plan, started.elapsed());
        report.passes -= layers.skipped_passes();
        report.instances -= layers.skipped_instances();
        self.layers.finish(layers);
        Ok(report)
    }

    fn present(
        &mut self,
        surface: SurfaceId,
        _hint: PresentHint,
    ) -> Result<PresentTimes, GpuError> {
        let entry = self
            .surfaces
            .get_mut(&surface)
            .ok_or(GpuError::UnknownSurface(surface))?;
        if let Some(present) = entry.presenter.as_mut() {
            let pixels = entry
                .pixels
                .as_ref()
                .ok_or_else(|| GpuError::DeviceFailure("surface has no executed frame".into()))?;
            present(pixels)?;
        }
        Ok(PresentTimes::default())
    }

    fn recover(&mut self) -> Result<RecoveryReport, GpuError> {
        self.discard_layers();
        Ok(RecoveryReport {
            rebuilt_surfaces: 0,
        })
    }

    fn resize_surface(&mut self, surface: SurfaceId, extent: Extent) -> Result<(), GpuError> {
        let entry = self
            .surfaces
            .get_mut(&surface)
            .ok_or(GpuError::UnknownSurface(surface))?;
        entry.extent = extent;
        entry.pixels = None;
        Ok(())
    }

    fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), GpuError> {
        self.surfaces
            .remove(&surface)
            .ok_or(GpuError::UnknownSurface(surface))?;
        if self.surfaces.is_empty() {
            self.discard_layers();
        }
        Ok(())
    }
}

impl GpuReadback for RefBackend {
    fn read_surface(&mut self, surface: SurfaceId) -> Result<SurfacePixels, GpuError> {
        let (extent, layer) = self.pixels(surface)?;
        Ok(SurfacePixels {
            extent,
            rgba8: to_rgba8(layer),
        })
    }
}
