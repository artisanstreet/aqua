use std::collections::HashMap;
use std::ops::Range;

use aqua_core::{Oklch, Rect};
use aqua_graph::{
    Blend, Coverage, CustomShaderId, Extent, FramePlan, LayerCache, LayerFrame, LoadOp, PassKind,
    ShaderId, TextureHandle, TextureRef, TransientId,
};
use aqua_protocol::GpuError;

use crate::binding::{BindGroups, Binding, Resource};
use crate::image::{copy, size, Image};
use crate::packing;
use crate::pipelines::{Pipeline, Pipelines, Program};
use crate::pool::Transients;
use crate::stream::{Growth, Rings, Slot, Staging};

#[derive(Clone, Copy)]
pub struct Gpu<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
}

pub struct Encoder {
    pub pipelines: Pipelines,
    pub layers: LayerCache,
    transients: Transients,
    staging: Staging,
    rings: Rings,
    groups: BindGroups,
    dummy: Image,
}

impl Encoder {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            pipelines: Pipelines::new(device),
            layers: LayerCache::default(),
            transients: Transients::default(),
            staging: Staging::new(device.limits().min_uniform_buffer_offset_alignment),
            rings: Rings::new(),
            groups: BindGroups::default(),
            dummy: Image::new(device, Extent::new(1, 1), wgpu::TextureFormat::Rgba8Unorm),
        }
    }

    pub fn release_idle(&mut self, device: &wgpu::Device) {
        self.groups.invalidate();
        self.transients.release();
        self.layers = LayerCache::default();
        self.staging = Staging::new(device.limits().min_uniform_buffer_offset_alignment);
        self.rings = Rings::new();
    }

    pub fn maintain(&mut self) {
        if self.transients.remove_idle() {
            self.groups.invalidate();
        }
    }

    pub fn pooled_bytes(&self) -> u64 {
        self.transients.bytes()
    }

    pub fn encode(
        &mut self,
        Gpu { device, queue }: Gpu<'_>,
        encoder: &mut wgpu::CommandEncoder,
        surface: &Image,
        persistent: &HashMap<TextureHandle, Image>,
        plan: &FramePlan,
        repaint: Option<[u32; 4]>,
    ) -> Result<LayerFrame, GpuError> {
        self.staging.reset();
        let layers = self.layers.begin(plan);
        let transient = self.transients.lease(device, &plan.textures, &layers);
        let textures = Textures {
            surface,
            transient: &transient,
            persistent,
        };
        let recorded = Recorder {
            device,
            pipelines: &mut self.pipelines,
            staging: &mut self.staging,
            dummy: &self.dummy,
            textures,
            ops: Vec::new(),
            active: None,
            pending_clear: Some(plan.clear),
            repaint,
        }
        .record(plan, &layers);
        let ops = match recorded {
            Ok(ops) => ops,
            Err(error) => {
                self.transients.restore(transient, &LayerFrame::default());
                return Err(error);
            }
        };
        if self.rings.upload(device, queue, &self.staging) == Growth::Replaced {
            self.groups.invalidate();
        }
        submit(device, encoder, &self.rings, &mut self.groups, ops);
        self.groups.finish_frame();
        self.transients.restore(transient, &layers);
        Ok(layers)
    }

    pub fn blit(
        &mut self,
        Gpu { device, queue }: Gpu<'_>,
        encoder: &mut wgpu::CommandEncoder,
        source: &Image,
        target: &Image,
    ) {
        self.staging.reset();
        let data = packing::uniform(target.extent, source.extent, 1.0, [0.0; 4], [0.0; 4], None);
        let uniform = self.staging.uniform(&data);
        if self.rings.upload(device, queue, &self.staging) == Growth::Replaced {
            self.groups.invalidate();
        }
        let pipeline = self.pipelines.builtin(device, Program::Copy, target.format);
        let draw = Draw::new(
            &pipeline,
            &self.pipelines.sampler,
            &self.dummy,
            &[source],
            uniform,
            Geometry::Fullscreen,
            full(target.extent),
        );
        let ops = vec![Op::Render(Batch {
            target: target.clone(),
            load: Load::Clear(wgpu::Color::TRANSPARENT),
            draws: vec![draw],
        })];
        submit(device, encoder, &self.rings, &mut self.groups, ops);
        self.groups.finish_frame();
    }
}

struct Textures<'a> {
    surface: &'a Image,
    transient: &'a HashMap<TransientId, Image>,
    persistent: &'a HashMap<TextureHandle, Image>,
}

impl Textures<'_> {
    fn at(&self, id: TextureRef) -> Result<&Image, GpuError> {
        match id {
            TextureRef::Surface => Ok(self.surface),
            TextureRef::Transient(id) => self
                .transient
                .get(&id)
                .ok_or_else(|| GpuError::DeviceFailure(format!("missing transient {}", id.0))),
            TextureRef::Persistent(id) => {
                self.persistent.get(&id).ok_or(GpuError::UnknownTexture(id))
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Load {
    Keep,
    Clear(wgpu::Color),
}

enum Geometry {
    Fullscreen,
    Instances {
        vertices: Range<u64>,
        instances: Range<u32>,
    },
}

struct Draw {
    pipeline: wgpu::RenderPipeline,
    binding: Binding,
    uniform: Slot,
    geometry: Geometry,
    scissor: [u32; 4],
}

impl Draw {
    fn new(
        pipeline: &Pipeline,
        sampler: &wgpu::Sampler,
        dummy: &Image,
        sources: &[&Image],
        uniform: Slot,
        geometry: Geometry,
        scissor: [u32; 4],
    ) -> Self {
        let mut resources: Vec<_> = (0..pipeline.textures)
            .map(|slot| {
                let image = sources.get(slot as usize).copied().unwrap_or(dummy);
                (16 + slot, Resource::Texture(image.clone()))
            })
            .collect();
        if pipeline.samples {
            resources.push((32, Resource::Sampler(sampler.clone())));
        }
        Self {
            pipeline: pipeline.render.clone(),
            binding: Binding {
                layout: pipeline.layout.clone(),
                uniform_size: uniform.size,
                resources,
            },
            uniform,
            geometry,
            scissor,
        }
    }
}

struct Batch {
    target: Image,
    load: Load,
    draws: Vec<Draw>,
}

enum Op {
    Render(Batch),
    Copy {
        source: wgpu::Texture,
        source_origin: [u32; 2],
        output: wgpu::Texture,
        dest_origin: [u32; 2],
        extent: Extent,
    },
    Compute {
        pipeline: wgpu::ComputePipeline,
        binding: Binding,
        uniform: Slot,
        groups: [u32; 3],
    },
}

struct Recorder<'a> {
    device: &'a wgpu::Device,
    pipelines: &'a mut Pipelines,
    staging: &'a mut Staging,
    dummy: &'a Image,
    textures: Textures<'a>,
    ops: Vec<Op>,
    active: Option<Batch>,
    pending_clear: Option<Oklch>,
    repaint: Option<[u32; 4]>,
}

impl Recorder<'_> {
    fn record(mut self, plan: &FramePlan, layers: &LayerFrame) -> Result<Vec<Op>, GpuError> {
        for pass in &plan.passes {
            if layers.skips(pass) {
                continue;
            }
            let &[target] = pass.writes.as_slice() else {
                return Err(GpuError::Unsupported("multiple attachments in one pass"));
            };
            self.pass(plan, pass, target)?;
        }
        self.flush();
        if let Some(color) = self.pending_clear.take() {
            self.clear_surface(color);
        }
        Ok(self.ops)
    }

    fn pass(
        &mut self,
        plan: &FramePlan,
        pass: &aqua_graph::Pass,
        target: TextureRef,
    ) -> Result<(), GpuError> {
        let output = self.textures.at(target)?.clone();
        let sources = pass
            .reads
            .iter()
            .map(|source| self.textures.at(*source).cloned())
            .collect::<Result<Vec<_>, _>>()?;
        let source_extent = sources.first().map_or(output.extent, |image| image.extent);
        let standard =
            packing::uniform(output.extent, source_extent, 1.0, [0.0; 4], [0.0; 4], None);
        let reads_surface = pass.reads.contains(&TextureRef::Surface);
        if target != TextureRef::Surface && reads_surface {
            self.settle_surface();
        }
        let sources: Vec<&Image> = sources.iter().collect();
        let scissor = full(output.extent);
        match &pass.kind {
            PassKind::SrgbaSolids { bounds, fills } => {
                let vertices: Vec<_> = bounds
                    .iter()
                    .zip(fills)
                    .map(|(rect, fill)| [packing::rect(*rect), fill.to_srgba()])
                    .collect();
                let draw = self.instanced(Program::Srgba, &output, &sources, &standard, &vertices);
                self.render(target, &output, pass.load, draw.into_iter().collect())
            }
            PassKind::Solids { instances } => {
                let vertices: Vec<_> = instances.iter().map(packing::solid).collect();
                let draw = self.instanced(Program::Solid, &output, &sources, &standard, &vertices);
                self.render(target, &output, pass.load, draw.into_iter().collect())
            }
            PassKind::Instanced {
                shader: ShaderId::Quad,
                instances,
            } => {
                let vertices: Vec<_> = instances.iter().map(packing::quad).collect();
                let draw = self.instanced(Program::Quad, &output, &sources, &standard, &vertices);
                self.render(target, &output, pass.load, draw.into_iter().collect())
            }
            PassKind::Shadows { instances } => {
                let vertices: Vec<_> = instances.iter().map(packing::shadow).collect();
                let draw = self.instanced(Program::Shadow, &output, &sources, &standard, &vertices);
                self.render(target, &output, pass.load, draw.into_iter().collect())
            }
            PassKind::Glyphs {
                coverage,
                instances,
                ..
            } => {
                let program = match coverage {
                    Coverage::Subpixel if self.pipelines.dual_source => Program::Subpixel,
                    _ => Program::Glyph,
                };
                let vertices: Vec<_> = instances.iter().map(packing::glyph).collect();
                let tone = coverage.tone(plan.text_tone);
                let uniform = packing::uniform(
                    output.extent,
                    source_extent,
                    1.0,
                    tone.ratios(),
                    [tone.contrast(), 0.0, 0.0, 0.0],
                    pass.kind.text_uniforms().as_ref(),
                );
                let draw = self.instanced(program, &output, &sources, &uniform, &vertices);
                self.render(target, &output, pass.load, draw.into_iter().collect())
            }
            PassKind::Slug { instances, .. } => {
                let vertices: Vec<_> = instances.iter().map(packing::slug).collect();
                let tone = plan.text_tone;
                let uniform = packing::uniform(
                    output.extent,
                    source_extent,
                    1.0,
                    tone.ratios(),
                    [tone.contrast(), 0.0, 0.0, 0.0],
                    pass.kind.text_uniforms().as_ref(),
                );
                let draw = self.instanced(Program::Slug, &output, &sources, &uniform, &vertices);
                self.render(target, &output, pass.load, draw.into_iter().collect())
            }
            PassKind::Images { instances } => {
                let mut draws = Vec::new();
                for group in instances.chunk_by(|a, b| {
                    a.source == b.source
                        && a.blend == b.blend
                        && a.mask.map(|mask| mask.source) == b.mask.map(|mask| mask.source)
                }) {
                    let first = &group[0];
                    let image = self.textures.at(first.source)?.clone();
                    let mask = first
                        .mask
                        .map(|mask| self.textures.at(mask.source).cloned())
                        .transpose()?;
                    if target != TextureRef::Surface
                        && group
                            .iter()
                            .any(|instance| instance.reads(TextureRef::Surface))
                    {
                        self.settle_surface();
                    }
                    let sources = [&image, mask.as_ref().unwrap_or(self.dummy)];
                    let vertices: Vec<_> = group.iter().map(packing::image).collect();
                    let range = self.staging.vertices(bytemuck::cast_slice(&vertices));
                    let uniform = self.staging.uniform(&standard);
                    let count = vertices.len() as u32;
                    let programs: &[Program] = match (first.blend, self.pipelines.dual_source) {
                        (Blend::Over, _) => &[Program::Image],
                        (Blend::Replace, true) => &[Program::Replace],
                        (Blend::Replace, false) => &[Program::ReplaceErase, Program::ReplaceAdd],
                    };
                    let pipelines: Vec<_> = programs
                        .iter()
                        .map(|program| self.pipelines.builtin(self.device, *program, output.format))
                        .collect();
                    let spans: Vec<Range<u32>> = match pipelines.len() {
                        1 => std::iter::once(0..count).collect(),
                        _ => (0..count).map(|index| index..index + 1).collect(),
                    };
                    for instances in spans {
                        for pipeline in &pipelines {
                            draws.push(Draw::new(
                                pipeline,
                                &self.pipelines.sampler,
                                self.dummy,
                                &sources,
                                uniform,
                                Geometry::Instances {
                                    vertices: range.clone(),
                                    instances: instances.clone(),
                                },
                                scissor,
                            ));
                        }
                    }
                }
                self.render(target, &output, pass.load, draws)
            }
            PassKind::Fullscreen {
                shader: ShaderId::LayerOver,
                opacity,
            } => {
                let uniform = packing::uniform(
                    output.extent,
                    source_extent,
                    *opacity,
                    [0.0; 4],
                    [0.0; 4],
                    None,
                );
                let draw = self.fullscreen(Program::Layer, &output, &sources, &uniform, scissor);
                self.render(target, &output, pass.load, vec![draw])
            }
            PassKind::Filter { shader, params } => {
                let program = match shader {
                    ShaderId::BlurDown => Program::BlurDown,
                    ShaderId::BlurUp => Program::BlurUp,
                    ShaderId::ColorMatrix => Program::ColorMatrix,
                    _ => return Err(GpuError::Unsupported("WebGPU filter shader")),
                };
                let uniform = packing::uniform(
                    output.extent,
                    source_extent,
                    1.0,
                    packing::rect(params.region),
                    params.values,
                    Some(&params.matrix.0),
                );
                let draw = self.fullscreen(program, &output, &sources, &uniform, scissor);
                self.render(target, &output, pass.load, vec![draw])
            }
            PassKind::Copy {
                source_origin,
                dest_origin,
                size,
                ..
            } => {
                self.clear_before_write(target, &output, pass.load)?;
                self.copy(
                    target,
                    &output,
                    &sources,
                    *source_origin,
                    *dest_origin,
                    *size,
                )
            }
            PassKind::Custom(spec) => {
                let pipeline = self.pipelines.custom(self.device, spec, output.format)?;
                let mut params = spec.params.clone();
                params.resize(params.len().next_multiple_of(4).max(4), 0.0);
                let uniform = self.staging.uniform(&params);
                let scissor = scissor_of(spec.bounds, output.extent);
                let draws = match is_empty(scissor) {
                    true => Vec::new(),
                    false => vec![Draw::new(
                        &pipeline,
                        &self.pipelines.sampler,
                        self.dummy,
                        &sources,
                        uniform,
                        Geometry::Fullscreen,
                        scissor,
                    )],
                };
                self.render(target, &output, pass.load, draws)
            }
            PassKind::Compute {
                shader: ShaderId::Custom(CustomShaderId(1)),
                groups,
                params,
            } => {
                let Some(source) = sources.first().copied() else {
                    return Err(GpuError::Unsupported("WebGPU compute without an input"));
                };
                if output.format != wgpu::TextureFormat::Rgba16Float {
                    return Err(GpuError::Unsupported(
                        "WebGPU compute output other than rgba16float",
                    ));
                }
                self.clear_before_write(target, &output, pass.load)?;
                self.flush();
                let program = self.pipelines.compute(self.device);
                let uniform = self.staging.uniform(params);
                self.ops.push(Op::Compute {
                    pipeline: program.pipeline,
                    binding: Binding {
                        layout: program.layout,
                        uniform_size: uniform.size,
                        resources: vec![
                            (16, Resource::Texture(source.clone())),
                            (48, Resource::Texture(output.clone())),
                        ],
                    },
                    uniform,
                    groups: *groups,
                });
                Ok(())
            }
            _ => Err(GpuError::Unsupported("WebGPU pass shader")),
        }
    }

    fn instanced<T: bytemuck::Pod>(
        &mut self,
        program: Program,
        output: &Image,
        sources: &[&Image],
        uniform: &[f32],
        vertices: &[T],
    ) -> Option<Draw> {
        if vertices.is_empty() {
            return None;
        }
        let pipeline = self.pipelines.builtin(self.device, program, output.format);
        let range = self.staging.vertices(bytemuck::cast_slice(vertices));
        let uniform = self.staging.uniform(uniform);
        Some(Draw::new(
            &pipeline,
            &self.pipelines.sampler,
            self.dummy,
            sources,
            uniform,
            Geometry::Instances {
                vertices: range,
                instances: 0..vertices.len() as u32,
            },
            full(output.extent),
        ))
    }

    fn fullscreen(
        &mut self,
        program: Program,
        output: &Image,
        sources: &[&Image],
        uniform: &[f32],
        scissor: [u32; 4],
    ) -> Draw {
        let pipeline = self.pipelines.builtin(self.device, program, output.format);
        let uniform = self.staging.uniform(uniform);
        Draw::new(
            &pipeline,
            &self.pipelines.sampler,
            self.dummy,
            sources,
            uniform,
            Geometry::Fullscreen,
            scissor,
        )
    }

    fn copy(
        &mut self,
        target: TextureRef,
        output: &Image,
        sources: &[&Image],
        source_origin: [u32; 2],
        dest_origin: [u32; 2],
        copy_size: Extent,
    ) -> Result<(), GpuError> {
        let Some(source) = sources.first().copied() else {
            return Err(GpuError::Unsupported("WebGPU copy without a source"));
        };
        let extent = Extent::new(
            copy_size
                .width
                .min(source.extent.width.saturating_sub(source_origin[0]))
                .min(output.extent.width.saturating_sub(dest_origin[0])),
            copy_size
                .height
                .min(source.extent.height.saturating_sub(source_origin[1]))
                .min(output.extent.height.saturating_sub(dest_origin[1])),
        );
        if target == TextureRef::Surface {
            self.settle_surface();
        }
        let destination = [dest_origin[0], dest_origin[1], extent.width, extent.height];
        let [x, y, width, height] = match (target, self.repaint) {
            (TextureRef::Surface, Some(region)) => intersect(destination, region),
            _ => destination,
        };
        if width == 0 || height == 0 {
            return Ok(());
        }
        let source_origin = [
            source_origin[0] + (x - dest_origin[0]),
            source_origin[1] + (y - dest_origin[1]),
        ];
        let dest_origin = [x, y];
        let extent = Extent::new(width, height);
        match source.format == output.format {
            true => {
                self.flush();
                self.ops.push(Op::Copy {
                    source: source.texture.clone(),
                    source_origin,
                    output: output.texture.clone(),
                    dest_origin,
                    extent,
                });
            }
            false => {
                let offset = [
                    source_origin[0] as f32 - dest_origin[0] as f32,
                    source_origin[1] as f32 - dest_origin[1] as f32,
                    0.0,
                    0.0,
                ];
                let uniform =
                    packing::uniform(output.extent, source.extent, 1.0, offset, [0.0; 4], None);
                let scissor = [dest_origin[0], dest_origin[1], extent.width, extent.height];
                let draw = self.fullscreen(Program::Copy, output, sources, &uniform, scissor);
                self.render(target, output, LoadOp::Load, vec![draw])?;
            }
        }
        Ok(())
    }

    fn render(
        &mut self,
        target: TextureRef,
        output: &Image,
        load: LoadOp,
        draws: Vec<Draw>,
    ) -> Result<(), GpuError> {
        if draws
            .iter()
            .flat_map(|draw| &draw.binding.resources)
            .any(|(_, resource)| matches!(resource, Resource::Texture(image) if image.serial == output.serial))
        {
            return Err(GpuError::Unsupported("a pass that samples its own target"));
        }
        let load = match (load, target) {
            (LoadOp::Clear(color), TextureRef::Surface) => {
                self.pending_clear = None;
                Some(Load::Clear(rgba(color)))
            }
            (LoadOp::DontCare, TextureRef::Surface) => {
                self.pending_clear = None;
                Some(Load::Clear(wgpu::Color::TRANSPARENT))
            }
            (LoadOp::Load, TextureRef::Surface) => self
                .pending_clear
                .take()
                .map(|color| Load::Clear(rgba(color))),
            (LoadOp::Clear(color), _) => Some(Load::Clear(rgba(color))),
            (LoadOp::DontCare, _) => Some(Load::Clear(wgpu::Color::TRANSPARENT)),
            (LoadOp::Load, _) => None,
        };
        let (load, draws) = match (target, self.repaint) {
            (TextureRef::Surface, Some(region)) => self.confine(output, load, draws, region),
            _ => (load, draws),
        };
        let continues = self
            .active
            .as_ref()
            .is_some_and(|batch| batch.target.serial == output.serial);
        match (load, continues) {
            (None, true) => {
                let batch = self
                    .active
                    .as_mut()
                    .expect("invariant: a continued batch is active");
                batch.draws.extend(draws);
            }
            (None, false) if draws.is_empty() => {}
            (load, _) => {
                self.flush();
                self.active = Some(Batch {
                    target: output.clone(),
                    load: load.unwrap_or(Load::Keep),
                    draws,
                });
            }
        }
        Ok(())
    }

    fn clear_before_write(
        &mut self,
        target: TextureRef,
        output: &Image,
        load: LoadOp,
    ) -> Result<(), GpuError> {
        match load {
            LoadOp::Load => Ok(()),
            LoadOp::Clear(_) | LoadOp::DontCare => self.render(target, output, load, Vec::new()),
        }
    }

    fn settle_surface(&mut self) {
        if let Some(color) = self.pending_clear.take() {
            self.flush();
            self.clear_surface(color);
        }
    }

    fn clear_surface(&mut self, color: Oklch) {
        let surface = self.textures.surface.clone();
        let batch = match self.repaint {
            None => Batch {
                target: surface,
                load: Load::Clear(rgba(color)),
                draws: Vec::new(),
            },
            Some(region) => Batch {
                draws: vec![self.clear_draw(&surface, color.to_gpu(), region)],
                target: surface,
                load: Load::Keep,
            },
        };
        self.ops.push(Op::Render(batch));
    }

    fn confine(
        &mut self,
        output: &Image,
        load: Option<Load>,
        draws: Vec<Draw>,
        region: [u32; 4],
    ) -> (Option<Load>, Vec<Draw>) {
        let mut confined: Vec<Draw> = draws
            .into_iter()
            .filter_map(|mut draw| {
                draw.scissor = intersect(draw.scissor, region);
                (!is_empty(draw.scissor)).then_some(draw)
            })
            .collect();
        match load {
            Some(Load::Clear(color)) => {
                let color = [color.r, color.g, color.b, color.a].map(|channel| channel as f32);
                confined.insert(0, self.clear_draw(output, color, region));
                (None, confined)
            }
            Some(Load::Keep) | None => (load, confined),
        }
    }

    fn clear_draw(&mut self, output: &Image, color: [f32; 4], region: [u32; 4]) -> Draw {
        self.fullscreen(Program::Clear, output, &[], &color, region)
    }

    fn flush(&mut self) {
        if let Some(batch) = self.active.take() {
            self.ops.push(Op::Render(batch));
        }
    }
}

fn submit(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    rings: &Rings,
    groups: &mut BindGroups,
    ops: Vec<Op>,
) {
    for op in ops {
        match op {
            Op::Render(batch) => {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &batch.target.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: match batch.load {
                                Load::Keep => wgpu::LoadOp::Load,
                                Load::Clear(color) => wgpu::LoadOp::Clear(color),
                            },
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
                let mut bound: Option<&wgpu::RenderPipeline> = None;
                for draw in &batch.draws {
                    if bound != Some(&draw.pipeline) {
                        pass.set_pipeline(&draw.pipeline);
                        bound = Some(&draw.pipeline);
                    }
                    let group = groups.group(device, rings.uniforms(), &draw.binding);
                    pass.set_bind_group(0, &group, &[draw.uniform.offset]);
                    let [x, y, width, height] = draw.scissor;
                    pass.set_scissor_rect(x, y, width, height);
                    match &draw.geometry {
                        Geometry::Fullscreen => pass.draw(0..4, 0..1),
                        Geometry::Instances {
                            vertices,
                            instances,
                        } => {
                            pass.set_vertex_buffer(0, rings.vertices().slice(vertices.clone()));
                            pass.draw(0..4, instances.clone());
                        }
                    }
                }
            }
            Op::Copy {
                source,
                source_origin,
                output,
                dest_origin,
                extent,
            } => encoder.copy_texture_to_texture(
                copy(&source, source_origin),
                copy(&output, dest_origin),
                size(extent),
            ),
            Op::Compute {
                pipeline,
                binding,
                uniform,
                groups: [x, y, z],
            } => {
                let group = groups.group(device, rings.uniforms(), &binding);
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &group, &[uniform.offset]);
                pass.dispatch_workgroups(x, y, z);
            }
        }
    }
}

fn full(extent: Extent) -> [u32; 4] {
    [0, 0, extent.width, extent.height]
}

fn intersect([x, y, width, height]: [u32; 4], [rx, ry, rwidth, rheight]: [u32; 4]) -> [u32; 4] {
    let left = x.max(rx);
    let top = y.max(ry);
    let right = (x + width).min(rx + rwidth);
    let bottom = (y + height).min(ry + rheight);
    [
        left,
        top,
        right.saturating_sub(left),
        bottom.saturating_sub(top),
    ]
}

fn is_empty([_, _, width, height]: [u32; 4]) -> bool {
    width == 0 || height == 0
}

fn scissor_of(bounds: Rect, extent: Extent) -> [u32; 4] {
    let left = (bounds.x.floor().max(0.0) as u32).min(extent.width);
    let top = (bounds.y.floor().max(0.0) as u32).min(extent.height);
    let right = (bounds.right().ceil().max(0.0) as u32).min(extent.width);
    let bottom = (bounds.bottom().ceil().max(0.0) as u32).min(extent.height);
    [
        left,
        top,
        right.saturating_sub(left),
        bottom.saturating_sub(top),
    ]
}

fn rgba(color: Oklch) -> wgpu::Color {
    let [r, g, b, a] = color.to_gpu().map(f64::from);
    wgpu::Color { r, g, b, a }
}
