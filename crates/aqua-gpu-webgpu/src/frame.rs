use std::collections::HashMap;

use aqua_core::{Oklch, Rect};
use aqua_graph::{
    Blend, Coverage, CustomShaderId, Extent, FramePlan, LoadOp, PassKind, ShaderId, TextureHandle,
    TextureRef, TransientId,
};
use aqua_protocol::GpuError;
use wgpu::util::DeviceExt;

use crate::packing;
use crate::pipelines::{Pipeline, Pipelines, Program};
use crate::{copy, format, size, Image};

struct Textures<'a> {
    surface: &'a Image,
    transient: HashMap<TransientId, Image>,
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

struct Command<'a> {
    encoder: &'a mut wgpu::CommandEncoder,
    device: &'a wgpu::Device,
    pipelines: &'a mut Pipelines,
    dummy: &'a Image,
}

pub fn encode(
    device: &wgpu::Device,
    pipelines: &mut Pipelines,
    encoder: &mut wgpu::CommandEncoder,
    surface: &Image,
    persistent: &HashMap<TextureHandle, Image>,
    dummy: &Image,
    plan: &FramePlan,
) -> Result<(), GpuError> {
    let transient = plan
        .textures
        .iter()
        .map(|texture| {
            (
                texture.id,
                Image::new(device, texture.extent, format(texture.format)),
            )
        })
        .collect();
    let textures = Textures {
        surface,
        transient,
        persistent,
    };
    let mut commands = Command {
        device,
        pipelines,
        encoder,
        dummy,
    };
    clear(commands.encoder, &surface.view, plan.clear);
    for pass in &plan.passes {
        let &[target] = pass.writes.as_slice() else {
            return Err(GpuError::Unsupported("multiple attachments in one pass"));
        };
        let output = textures.at(target)?;
        let sources = pass
            .reads
            .iter()
            .map(|source| textures.at(*source))
            .collect::<Result<Vec<_>, _>>()?;
        let source_extent = sources.first().map_or(output.extent, |image| image.extent);
        let standard =
            packing::uniform(output.extent, source_extent, 1.0, [0.0; 4], [0.0; 4], None);
        let render = |commands: &mut Command<'_>, program, instances: Instances<'_>| {
            let pipeline = commands.pipelines.builtin(device, program, output.format);
            draw(
                commands.encoder,
                device,
                &output.view,
                &pipeline,
                &commands.pipelines.sampler,
                commands.dummy,
                &sources,
                &standard,
                instances,
                pass.load,
                None,
            );
        };
        match &pass.kind {
            PassKind::SrgbaSolids { bounds, fills } => {
                let vertices: Vec<_> = bounds
                    .iter()
                    .zip(fills)
                    .map(|(rect, fill)| [packing::rect(*rect), fill.to_srgba()])
                    .collect();
                render(&mut commands, Program::Srgba, Instances::of(&vertices));
            }
            PassKind::Solids { instances } => {
                let vertices: Vec<_> = instances.iter().map(packing::solid).collect();
                render(&mut commands, Program::Solid, Instances::of(&vertices));
            }
            PassKind::Instanced {
                shader: ShaderId::Quad,
                instances,
            } => {
                let vertices: Vec<_> = instances.iter().map(packing::quad).collect();
                render(&mut commands, Program::Quad, Instances::of(&vertices));
            }
            PassKind::Shadows { instances } => {
                let vertices: Vec<_> = instances.iter().map(packing::shadow).collect();
                render(&mut commands, Program::Shadow, Instances::of(&vertices));
            }
            PassKind::Glyphs {
                coverage,
                instances,
                ..
            } => {
                let program = match coverage {
                    Coverage::Subpixel if commands.pipelines.dual_source => Program::Subpixel,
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
                draw_builtin(
                    &mut commands,
                    output,
                    &sources,
                    program,
                    &uniform,
                    Instances::of(&vertices),
                    pass.load,
                    None,
                );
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
                draw_builtin(
                    &mut commands,
                    output,
                    &sources,
                    Program::Slug,
                    &uniform,
                    Instances::of(&vertices),
                    pass.load,
                    None,
                );
            }
            PassKind::Images { instances } => {
                if let LoadOp::Clear(color) = pass.load {
                    clear(commands.encoder, &output.view, color);
                }
                for group in instances.chunk_by(|a, b| {
                    a.source == b.source
                        && a.blend == b.blend
                        && a.mask.map(|mask| mask.source) == b.mask.map(|mask| mask.source)
                }) {
                    let first = &group[0];
                    let image = textures.at(first.source)?;
                    let mask = first
                        .mask
                        .map(|mask| textures.at(mask.source))
                        .transpose()?;
                    let sources = [image, mask.unwrap_or(commands.dummy)];
                    if first.blend == Blend::Replace && !commands.pipelines.dual_source {
                        let previous = Image::new(device, output.extent, output.format);
                        for instance in group {
                            commands.encoder.copy_texture_to_texture(
                                copy(&output.texture, [0, 0]),
                                copy(&previous.texture, [0, 0]),
                                size(output.extent),
                            );
                            let vertex = [packing::image(instance)];
                            draw_builtin(
                                &mut commands,
                                output,
                                &[sources[0], sources[1], &previous],
                                Program::ReplaceSampled,
                                &standard,
                                Instances::of(&vertex),
                                LoadOp::Load,
                                None,
                            );
                        }
                    } else {
                        let program = match first.blend {
                            Blend::Replace => Program::Replace,
                            Blend::Over => Program::Image,
                        };
                        let vertices: Vec<_> = group.iter().map(packing::image).collect();
                        draw_builtin(
                            &mut commands,
                            output,
                            &sources,
                            program,
                            &standard,
                            Instances::of(&vertices),
                            LoadOp::Load,
                            None,
                        );
                    }
                }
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
                draw_builtin(
                    &mut commands,
                    output,
                    &sources,
                    Program::Layer,
                    &uniform,
                    Instances::Fullscreen,
                    pass.load,
                    None,
                );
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
                draw_builtin(
                    &mut commands,
                    output,
                    &sources,
                    program,
                    &uniform,
                    Instances::Fullscreen,
                    pass.load,
                    None,
                );
            }
            PassKind::Copy {
                source_origin,
                dest_origin,
                size,
                ..
            } => {
                copy_pass(
                    &mut commands,
                    output,
                    &sources,
                    *source_origin,
                    *dest_origin,
                    *size,
                )?;
            }
            PassKind::Custom(spec) => {
                let pipeline = commands.pipelines.custom(device, spec, output.format)?;
                let mut uniform = spec.params.clone();
                uniform.resize(uniform.len().next_multiple_of(4).max(4), 0.0);
                draw(
                    commands.encoder,
                    device,
                    &output.view,
                    &pipeline,
                    &commands.pipelines.sampler,
                    commands.dummy,
                    &sources,
                    &uniform,
                    Instances::Fullscreen,
                    pass.load,
                    Some(scissor(spec.bounds, output.extent)),
                );
            }
            PassKind::Compute {
                shader: ShaderId::Custom(CustomShaderId(1)),
                groups,
                params,
            } => {
                let Some(source) = sources.first() else {
                    return Err(GpuError::Unsupported("WebGPU compute without an input"));
                };
                if output.format != wgpu::TextureFormat::Rgba16Float {
                    return Err(GpuError::Unsupported(
                        "WebGPU compute output other than rgba16float",
                    ));
                }
                compute(&mut commands, source, output, *groups, params);
            }
            _ => return Err(GpuError::Unsupported("WebGPU pass shader")),
        }
    }
    Ok(())
}

fn scissor(bounds: Rect, extent: Extent) -> [u32; 4] {
    let left = (bounds.x.floor() as u32).min(extent.width);
    let top = (bounds.y.floor() as u32).min(extent.height);
    let right = (bounds.right().ceil() as u32).min(extent.width);
    let bottom = (bounds.bottom().ceil() as u32).min(extent.height);
    [
        left,
        top,
        right.saturating_sub(left),
        bottom.saturating_sub(top),
    ]
}

fn copy_pass(
    commands: &mut Command<'_>,
    output: &Image,
    sources: &[&Image],
    source_origin: [u32; 2],
    dest_origin: [u32; 2],
    copy_size: Extent,
) -> Result<(), GpuError> {
    let Some(source) = sources.first() else {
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
    if extent.is_empty() {
        return Ok(());
    }
    if source.format == output.format {
        commands.encoder.copy_texture_to_texture(
            copy(&source.texture, source_origin),
            copy(&output.texture, dest_origin),
            size(extent),
        );
    } else {
        let offset = [
            source_origin[0] as f32 - dest_origin[0] as f32,
            source_origin[1] as f32 - dest_origin[1] as f32,
            0.0,
            0.0,
        ];
        let uniform = packing::uniform(output.extent, source.extent, 1.0, offset, [0.0; 4], None);
        let scissor = [dest_origin[0], dest_origin[1], extent.width, extent.height];
        draw_builtin(
            commands,
            output,
            sources,
            Program::Copy,
            &uniform,
            Instances::Fullscreen,
            LoadOp::Load,
            Some(scissor),
        );
    }
    Ok(())
}

fn compute(
    commands: &mut Command<'_>,
    source: &Image,
    output: &Image,
    groups: [u32; 3],
    params: &[f32; 4],
) {
    let pipeline = commands.pipelines.compute(commands.device);
    let uniform = buffer(
        commands.device,
        bytemuck::cast_slice(params),
        wgpu::BufferUsages::UNIFORM,
    );
    let group = commands
        .device
        .create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 16,
                    resource: wgpu::BindingResource::TextureView(&source.view),
                },
                wgpu::BindGroupEntry {
                    binding: 48,
                    resource: wgpu::BindingResource::TextureView(&output.view),
                },
            ],
        });
    let mut pass = commands.encoder.begin_compute_pass(&Default::default());
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, &group, &[]);
    pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
}

enum Instances<'a> {
    Fullscreen,
    Vertex { bytes: &'a [u8], count: u32 },
}

impl<'a> Instances<'a> {
    fn of<T: bytemuck::Pod>(vertices: &'a [T]) -> Self {
        Self::Vertex {
            bytes: bytemuck::cast_slice(vertices),
            count: vertices.len() as u32,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_builtin(
    commands: &mut Command<'_>,
    output: &Image,
    sources: &[&Image],
    program: Program,
    uniform: &[f32],
    instances: Instances<'_>,
    load: LoadOp,
    scissor: Option<[u32; 4]>,
) {
    let pipeline = commands
        .pipelines
        .builtin(commands.device, program, output.format);
    draw(
        commands.encoder,
        commands.device,
        &output.view,
        &pipeline,
        &commands.pipelines.sampler,
        commands.dummy,
        sources,
        uniform,
        instances,
        load,
        scissor,
    );
}

fn buffer(device: &wgpu::Device, contents: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents,
        usage,
    })
}

#[allow(clippy::too_many_arguments)]
fn draw(
    encoder: &mut wgpu::CommandEncoder,
    device: &wgpu::Device,
    output: &wgpu::TextureView,
    pipeline: &Pipeline,
    sampler: &wgpu::Sampler,
    dummy: &Image,
    sources: &[&Image],
    uniform: &[f32],
    instances: Instances<'_>,
    load: LoadOp,
    scissor: Option<[u32; 4]>,
) {
    let instance = match instances {
        Instances::Vertex { count: 0, .. } => {
            if let LoadOp::Clear(color) = load {
                clear(encoder, output, color);
            }
            return;
        }
        Instances::Vertex { bytes, count } => {
            Some((buffer(device, bytes, wgpu::BufferUsages::VERTEX), count))
        }
        Instances::Fullscreen => None,
    };
    if let Some([_, _, 0, _] | [_, _, _, 0]) = scissor {
        if let LoadOp::Clear(color) = load {
            clear(encoder, output, color);
        }
        return;
    }
    let uniform = buffer(
        device,
        bytemuck::cast_slice(uniform),
        wgpu::BufferUsages::UNIFORM,
    );
    let mut entries = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: uniform.as_entire_binding(),
    }];
    entries.extend((0..pipeline.textures).map(|slot| wgpu::BindGroupEntry {
        binding: 16 + slot,
        resource: wgpu::BindingResource::TextureView(
            &sources.get(slot as usize).copied().unwrap_or(dummy).view,
        ),
    }));
    if pipeline.samples {
        entries.push(wgpu::BindGroupEntry {
            binding: 32,
            resource: wgpu::BindingResource::Sampler(sampler),
        });
    }
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.layout,
        entries: &entries,
    });
    let mut pass = start(encoder, output, load);
    pass.set_pipeline(&pipeline.render);
    pass.set_bind_group(0, &group, &[]);
    if let Some([x, y, width, height]) = scissor {
        pass.set_scissor_rect(x, y, width, height);
    }
    let count = match &instance {
        Some((instance, count)) => {
            pass.set_vertex_buffer(0, instance.slice(..));
            *count
        }
        None => 1,
    };
    pass.draw(0..4, 0..count);
}

fn rgba(color: Oklch) -> wgpu::Color {
    let [r, g, b, a] = color.to_gpu().map(f64::from);
    wgpu::Color { r, g, b, a }
}

fn start<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    output: &wgpu::TextureView,
    load: LoadOp,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: output,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: match load {
                    LoadOp::Clear(color) => wgpu::LoadOp::Clear(rgba(color)),
                    LoadOp::Load => wgpu::LoadOp::Load,
                    LoadOp::DontCare => wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                },
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    })
}

fn clear(encoder: &mut wgpu::CommandEncoder, output: &wgpu::TextureView, color: Oklch) {
    drop(start(encoder, output, LoadOp::Clear(color)));
}

pub fn blit(
    device: &wgpu::Device,
    pipelines: &mut Pipelines,
    encoder: &mut wgpu::CommandEncoder,
    source: &Image,
    output: &wgpu::TextureView,
    format: wgpu::TextureFormat,
) {
    let uniform = packing::uniform(source.extent, source.extent, 1.0, [0.0; 4], [0.0; 4], None);
    let pipeline = pipelines.builtin(device, Program::Copy, format);
    draw(
        encoder,
        device,
        output,
        &pipeline,
        &pipelines.sampler,
        source,
        &[source],
        &uniform,
        Instances::Fullscreen,
        LoadOp::DontCare,
        None,
    );
}
