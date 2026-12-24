use std::collections::HashMap;

use aqua_graph::{
    Extent, FramePlan, LayerFrame, LoadOp, Pass, PassKind, ShaderId, TextureRef, TransientId,
};
use aqua_protocol::GpuError;

use crate::filter::{blur_down, blur_up, color_matrix};
use crate::kernels::{ComputeCall, Kernels};
pub use crate::packed::BgraFrame;
use crate::raster::{composite_layer, draw_quad, premultiplied, Layer};
use crate::sample::draw_image;
use crate::shadow::draw_shadow;
use crate::sprites::{draw_images, draw_ink_slug, Textures};

pub struct Frame<'a> {
    plan: &'a FramePlan,
    persistent: &'a Textures,
    kernels: &'a Kernels,
    surface: Option<Layer>,
    transients: HashMap<TransientId, Layer>,
}

fn failure(detail: impl Into<String>) -> GpuError {
    GpuError::DeviceFailure(detail.into())
}

fn layer_of(extent: Extent) -> Layer {
    Layer::transparent(extent.width as usize, extent.height as usize)
}

impl<'a> Frame<'a> {
    pub fn new(plan: &'a FramePlan, persistent: &'a Textures, kernels: &'a Kernels) -> Self {
        let clear = premultiplied(plan.clear);
        Self {
            plan,
            persistent,
            kernels,
            surface: Some(Layer::filled(
                plan.extent.width as usize,
                plan.extent.height as usize,
                clear,
            )),
            transients: HashMap::new(),
        }
    }

    fn extent_of(&self, reference: TextureRef) -> Result<Extent, GpuError> {
        match reference {
            TextureRef::Surface => Ok(self.plan.extent),
            TextureRef::Transient(id) => self
                .plan
                .texture(id)
                .map(|texture| texture.extent)
                .ok_or_else(|| failure(format!("unknown transient {}", id.0))),
            TextureRef::Persistent(handle) => self
                .persistent
                .get(handle)
                .map(|texture| texture.extent)
                .ok_or_else(|| failure(format!("unknown persistent texture {}", handle.0))),
        }
    }

    fn read(&self, reference: TextureRef) -> Result<&Layer, GpuError> {
        match reference {
            TextureRef::Surface => self
                .surface
                .as_ref()
                .ok_or_else(|| failure("surface is being written")),
            TextureRef::Transient(id) => self
                .transients
                .get(&id)
                .ok_or_else(|| failure(format!("transient {} was never written", id.0))),
            TextureRef::Persistent(handle) => Err(failure(format!(
                "persistent texture {} is not a render layer",
                handle.0
            ))),
        }
    }

    fn take(&mut self, reference: TextureRef) -> Result<Layer, GpuError> {
        let extent = self.extent_of(reference)?;
        match reference {
            TextureRef::Surface => self
                .surface
                .take()
                .ok_or_else(|| failure("surface is being written")),
            TextureRef::Transient(id) => Ok(self
                .transients
                .remove(&id)
                .unwrap_or_else(|| layer_of(extent))),
            TextureRef::Persistent(_) => Err(failure("persistent textures are not render targets")),
        }
    }

    fn restore(&mut self, reference: TextureRef, layer: Layer) {
        match reference {
            TextureRef::Surface => self.surface = Some(layer),
            TextureRef::Transient(id) => {
                self.transients.insert(id, layer);
            }
            TextureRef::Persistent(_) => {}
        }
    }

    fn inputs(&self, pass: &Pass) -> Result<Vec<&Layer>, GpuError> {
        pass.reads.iter().map(|read| self.read(*read)).collect()
    }

    pub fn run(self) -> Result<Layer, GpuError> {
        self.run_retained(&LayerFrame::default(), &mut HashMap::new())
    }

    pub(crate) fn run_retained(
        mut self,
        layers: &LayerFrame,
        retained: &mut HashMap<TransientId, Layer>,
    ) -> Result<Layer, GpuError> {
        self.transients = std::mem::take(retained);
        self.transients.retain(|id, _| layers.reuses(*id));
        for pass in &self.plan.passes {
            if layers.skips(pass) {
                continue;
            }
            let [target_ref] = pass.writes.as_slice() else {
                return Err(GpuError::Unsupported(
                    "passes with several or no render targets",
                ));
            };
            let mut target = self.take(*target_ref)?;
            match pass.load {
                LoadOp::Clear(color) => {
                    let fill = premultiplied(color);
                    target.pixels.iter_mut().for_each(|pixel| *pixel = fill);
                }
                LoadOp::Load | LoadOp::DontCare => {}
            }
            let outcome = self.execute(pass, &mut target);
            self.restore(*target_ref, target);
            outcome?;
        }
        self.transients.retain(|id, _| layers.retains(*id));
        *retained = self.transients;
        self.surface.ok_or_else(|| failure("surface was lost"))
    }

    fn execute(&self, pass: &Pass, target: &mut Layer) -> Result<(), GpuError> {
        match &pass.kind {
            PassKind::SrgbaSolids { bounds, fills } => {
                for (&bounds, &fill) in bounds.iter().zip(fills) {
                    draw_quad(
                        target,
                        &aqua_graph::SolidInstance {
                            bounds,
                            fill: aqua_graph::SolidColor::Srgba(fill),
                        }
                        .quad(),
                    );
                }
                Ok(())
            }
            PassKind::Solids { instances } => {
                instances
                    .iter()
                    .for_each(|instance| draw_quad(target, &instance.quad()));
                Ok(())
            }
            PassKind::Instanced {
                shader: ShaderId::Quad,
                instances,
            } => {
                instances
                    .iter()
                    .for_each(|instance| draw_quad(target, instance));
                Ok(())
            }
            PassKind::Instanced { .. } => Err(GpuError::Unsupported(
                "instanced shaders other than the quad",
            )),
            PassKind::Shadows { instances } => {
                instances
                    .iter()
                    .for_each(|instance| draw_shadow(target, instance));
                Ok(())
            }
            PassKind::Glyphs {
                ink,
                atlas,
                coverage,
                instances,
            } => {
                let atlas = self
                    .persistent
                    .get(*atlas)
                    .ok_or_else(|| failure(format!("unknown atlas {}", atlas.0)))?;
                crate::sprites::draw_mask_glyphs(
                    target,
                    atlas,
                    instances,
                    coverage.tone(self.plan.text_tone),
                    *coverage == aqua_graph::Coverage::Subpixel,
                    ink.as_ref(),
                );
                Ok(())
            }
            PassKind::Slug {
                ink,
                store,
                instances,
                shimmer,
            } => {
                let store = self
                    .persistent
                    .get(*store)
                    .ok_or_else(|| failure(format!("unknown slug store {}", store.0)))?;
                draw_ink_slug(
                    target,
                    store,
                    instances,
                    *shimmer,
                    self.plan.text_tone,
                    ink.as_ref(),
                );
                Ok(())
            }
            PassKind::Images { instances } => {
                for image in instances {
                    match image.source {
                        TextureRef::Persistent(handle) => {
                            self.persistent.get(handle).ok_or_else(|| {
                                failure(format!("unknown image texture {}", handle.0))
                            })?;
                            draw_images(target, self.persistent, std::slice::from_ref(image));
                        }
                        source => {
                            let mask = match image.mask {
                                Some(
                                    mask @ aqua_graph::ImageMask {
                                        source: TextureRef::Persistent(handle),
                                        ..
                                    },
                                ) => Some((
                                    self.persistent.get(handle).ok_or_else(|| {
                                        failure(format!("unknown mask texture {}", handle.0))
                                    })?,
                                    mask,
                                )),
                                Some(_) => {
                                    return Err(failure("image masks must be persistent textures"))
                                }
                                None => None,
                            };
                            draw_image(target, self.read(source)?, image, mask)
                        }
                    }
                }
                Ok(())
            }
            PassKind::Fullscreen {
                shader: ShaderId::LayerOver,
                opacity,
            } => {
                let source = self.read(
                    *pass
                        .reads
                        .first()
                        .ok_or_else(|| failure("layer pass without a source"))?,
                )?;
                match (source.width == target.width, source.height == target.height) {
                    (true, true) => {
                        composite_layer(target, source, *opacity);
                        Ok(())
                    }
                    _ => Err(failure("layer and target extents differ")),
                }
            }
            PassKind::Fullscreen { .. } => Err(GpuError::Unsupported(
                "fullscreen shaders other than layer-over",
            )),
            PassKind::Filter { shader, params } => {
                let source = self.read(
                    *pass
                        .reads
                        .first()
                        .ok_or_else(|| failure("filter pass without a source"))?,
                )?;
                match shader {
                    ShaderId::BlurDown => {
                        blur_down(source, target, params);
                        Ok(())
                    }
                    ShaderId::BlurUp => {
                        blur_up(source, target, params);
                        Ok(())
                    }
                    ShaderId::ColorMatrix => color_matrix(source, target, params)
                        .then_some(())
                        .ok_or_else(|| failure("color matrix source and target extents differ")),
                    _ => Err(GpuError::Unsupported(
                        "filter shaders other than the blur pyramid and the color matrix",
                    )),
                }
            }
            PassKind::Copy {
                source_origin,
                dest_origin,
                size,
                ..
            } => {
                let source = self.read(
                    *pass
                        .reads
                        .first()
                        .ok_or_else(|| failure("copy without a source"))?,
                )?;
                let fits = |origin: [u32; 2], width: usize, height: usize| {
                    (origin[0] + size.width) as usize <= width
                        && (origin[1] + size.height) as usize <= height
                };
                match fits(*source_origin, source.width, source.height)
                    && fits(*dest_origin, target.width, target.height)
                {
                    true => {
                        for row in 0..size.height as usize {
                            for column in 0..size.width as usize {
                                let pixel = source.at(
                                    source_origin[0] as usize + column,
                                    source_origin[1] as usize + row,
                                );
                                target.put(
                                    dest_origin[0] as usize + column,
                                    dest_origin[1] as usize + row,
                                    pixel,
                                );
                            }
                        }
                        Ok(())
                    }
                    false => Err(failure("copy region exceeds a texture")),
                }
            }
            PassKind::Compute {
                shader: ShaderId::Custom(id),
                groups,
                params,
            } => {
                let kernel = self
                    .kernels
                    .compute(*id)
                    .ok_or(GpuError::Unsupported("unregistered compute kernel"))?;
                let inputs = self.inputs(pass)?;
                kernel(
                    &ComputeCall {
                        groups: *groups,
                        params: *params,
                    },
                    &inputs,
                    target,
                );
                Ok(())
            }
            PassKind::Compute { .. } => {
                Err(GpuError::Unsupported("compute shaders other than custom"))
            }
            PassKind::Custom(spec) => {
                match spec.reference {
                    Some(sample) => {
                        let width = target.width.max(1);
                        let height = target.height.max(1);
                        for (index, pixel) in target.pixels.iter_mut().enumerate() {
                            let uv = [
                                (index % width) as f32 / width as f32 + 0.5 / width as f32,
                                (index / width) as f32 / height as f32 + 0.5 / height as f32,
                            ];
                            *pixel = (sample.0)(&spec.params, uv);
                        }
                    }
                    None => {
                        let kernel = self
                            .kernels
                            .custom(&spec.name)
                            .ok_or(GpuError::Unsupported("unregistered custom pass"))?;
                        let inputs = self.inputs(pass)?;
                        kernel(spec, &inputs, target);
                    }
                }
                Ok(())
            }
        }
    }
}
