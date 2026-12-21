use std::collections::HashMap;

use aqua_graph::CustomPassSpec;
use aqua_protocol::GpuError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Program {
    Srgba,
    Solid,
    Quad,
    Shadow,
    Glyph,
    Subpixel,
    Slug,
    Image,
    Replace,
    ReplaceErase,
    ReplaceAdd,
    Layer,
    Copy,
    BlurDown,
    BlurUp,
    ColorMatrix,
    Clear,
}

impl Program {
    fn entries(self) -> (&'static str, &'static str) {
        match self {
            Self::Srgba => ("vs_srgba", "ps_solid"),
            Self::Solid => ("vs_solid", "ps_solid"),
            Self::Quad => ("vs_quad", "ps_quad"),
            Self::Shadow => ("vs_shadow", "ps_shadow"),
            Self::Glyph => ("vs_glyph", "ps_glyph"),
            Self::Subpixel => ("vs_glyph", "ps_glyph_subpixel"),
            Self::Slug => ("vs_slug", "ps_slug"),
            Self::Image => ("vs_image", "ps_image"),
            Self::Replace => ("vs_image", "ps_image_replace"),
            Self::ReplaceErase => ("vs_image", "ps_image_replace_erase"),
            Self::ReplaceAdd => ("vs_image", "ps_image_replace_add"),
            Self::Layer => ("vs_fullscreen", "ps_layer"),
            Self::Copy => ("vs_fullscreen", "ps_copy"),
            Self::BlurDown => ("vs_fullscreen", "ps_blur_down"),
            Self::BlurUp => ("vs_fullscreen", "ps_blur_up"),
            Self::ColorMatrix => ("vs_fullscreen", "ps_color_matrix"),
            Self::Clear => ("vs_clear", "ps_clear"),
        }
    }

    fn vertices(self) -> (usize, bool) {
        match self {
            Self::Srgba => (2, false),
            Self::Solid => (2, true),
            Self::Quad => (10, false),
            Self::Glyph | Self::Subpixel => (4, false),
            Self::Shadow
            | Self::Image
            | Self::Replace
            | Self::ReplaceErase
            | Self::ReplaceAdd
            | Self::Slug => (5, false),
            _ => (0, false),
        }
    }

    fn blend(self) -> Option<wgpu::BlendState> {
        match self {
            Self::Copy | Self::BlurDown | Self::BlurUp | Self::ColorMatrix | Self::Clear => None,
            Self::ReplaceErase => {
                let component = wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Zero,
                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                };
                Some(wgpu::BlendState {
                    color: component,
                    alpha: component,
                })
            }
            Self::ReplaceAdd => {
                let component = wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                };
                Some(wgpu::BlendState {
                    color: component,
                    alpha: component,
                })
            }
            Self::Subpixel | Self::Replace => {
                let component = wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::OneMinusSrc1,
                    operation: wgpu::BlendOperation::Add,
                };
                Some(wgpu::BlendState {
                    color: component,
                    alpha: wgpu::BlendComponent {
                        dst_factor: wgpu::BlendFactor::OneMinusSrc1Alpha,
                        ..component
                    },
                })
            }
            _ => Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        }
    }

    fn bindings(self) -> (u32, bool) {
        match self {
            Self::Glyph
            | Self::Subpixel
            | Self::Slug
            | Self::Layer
            | Self::Copy
            | Self::ColorMatrix => (1, false),
            Self::Image | Self::Replace | Self::ReplaceErase | Self::ReplaceAdd => (2, false),
            Self::BlurDown | Self::BlurUp => (1, true),
            _ => (0, false),
        }
    }
}

#[derive(Clone)]
pub struct Pipeline {
    pub render: wgpu::RenderPipeline,
    pub layout: wgpu::BindGroupLayout,
    pub textures: u32,
    pub samples: bool,
}

#[derive(Clone)]
pub struct ComputeProgram {
    pub pipeline: wgpu::ComputePipeline,
    pub layout: wgpu::BindGroupLayout,
}

pub struct Pipelines {
    builtins: HashMap<(Program, wgpu::TextureFormat), Pipeline>,
    customs: HashMap<(&'static str, &'static str, wgpu::TextureFormat), Pipeline>,
    compute: Option<ComputeProgram>,
    pub sampler: wgpu::Sampler,
    pub dual_source: bool,
}

impl Pipelines {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            builtins: HashMap::new(),
            customs: HashMap::new(),
            compute: None,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            dual_source: device
                .features()
                .contains(wgpu::Features::DUAL_SOURCE_BLENDING),
        }
    }

    pub fn builtin(
        &mut self,
        device: &wgpu::Device,
        program: Program,
        format: wgpu::TextureFormat,
    ) -> Pipeline {
        self.builtins
            .entry((program, format))
            .or_insert_with(|| {
                let (vertex, fragment) = program.entries();
                let vertex_source = match program {
                    Program::Clear => include_str!("clear.wgsl"),
                    Program::Subpixel | Program::Replace => source(fragment),
                    _ => source(vertex),
                };
                let generated;
                let fragment_source = match program {
                    Program::Clear => include_str!("clear.wgsl"),
                    Program::ReplaceErase | Program::ReplaceAdd => {
                        generated =
                            format!("{}\n{}", source("ps_image"), include_str!("replace.wgsl"));
                        &generated
                    }
                    _ => source(fragment),
                };
                let (textures, samples) = program.bindings();
                create(
                    device,
                    (vertex, vertex_source),
                    (fragment, fragment_source),
                    format,
                    program.vertices(),
                    program.blend(),
                    textures,
                    samples,
                )
            })
            .clone()
    }

    pub fn custom(
        &mut self,
        device: &wgpu::Device,
        spec: &CustomPassSpec,
        format: wgpu::TextureFormat,
    ) -> Result<Pipeline, GpuError> {
        let shader = spec
            .compiled
            .as_ref()
            .filter(|shader| !shader.wgsl.is_empty())
            .ok_or(GpuError::Unsupported("custom shader without WGSL"))?;
        Ok(self
            .customs
            .entry((shader.entry, shader.wgsl, format))
            .or_insert_with(|| {
                create(
                    device,
                    ("vs_custom", source("vs_custom")),
                    (shader.entry, shader.wgsl),
                    format,
                    (0, false),
                    None,
                    8,
                    true,
                )
            })
            .clone())
    }

    pub fn compute(&mut self, device: &wgpu::Device) -> ComputeProgram {
        self.compute
            .get_or_insert_with(|| {
                let name = "cs_row_box_blur";
                let module = module(device, name, source(name));
                let visibility = wgpu::ShaderStages::COMPUTE;
                let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some(name),
                    entries: &[
                        uniform_entry(0, visibility),
                        wgpu::BindGroupLayoutEntry {
                            binding: 16,
                            visibility,
                            ty: wgpu::BindingType::Texture {
                                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                                view_dimension: wgpu::TextureViewDimension::D2,
                                multisampled: false,
                            },
                            count: None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 48,
                            visibility,
                            ty: wgpu::BindingType::StorageTexture {
                                access: wgpu::StorageTextureAccess::WriteOnly,
                                format: wgpu::TextureFormat::Rgba16Float,
                                view_dimension: wgpu::TextureViewDimension::D2,
                            },
                            count: None,
                        },
                    ],
                });
                let pipeline_layout =
                    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some(name),
                        bind_group_layouts: &[Some(&layout)],
                        immediate_size: 0,
                    });
                let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(name),
                    layout: Some(&pipeline_layout),
                    module: &module,
                    entry_point: Some(name),
                    compilation_options: Default::default(),
                    cache: None,
                });
                ComputeProgram { pipeline, layout }
            })
            .clone()
    }
}

fn uniform_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: true,
            min_binding_size: None,
        },
        count: None,
    }
}

fn source(entry: &str) -> &'static str {
    aqua_shaders::find_wgsl(entry).expect("invariant: WebGPU shader entry has a built-in source")
}

fn module(device: &wgpu::Device, name: &str, source: &str) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(name),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}

#[allow(clippy::too_many_arguments)]
fn create(
    device: &wgpu::Device,
    (vertex, vertex_source): (&str, &str),
    (fragment, fragment_source): (&str, &str),
    format: wgpu::TextureFormat,
    (vectors, integer): (usize, bool),
    blend: Option<wgpu::BlendState>,
    textures: u32,
    samples: bool,
) -> Pipeline {
    let vertex_module = module(device, vertex, vertex_source);
    let fragment_module = match vertex_source == fragment_source {
        true => vertex_module.clone(),
        false => module(device, fragment, fragment_source),
    };
    let visibility = wgpu::ShaderStages::VERTEX_FRAGMENT;
    let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty,
        count: None,
    };
    let mut entries = vec![uniform_entry(0, visibility)];
    entries.extend((0..textures).map(|slot| {
        entry(
            16 + slot,
            wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float {
                    filterable: samples,
                },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
        )
    }));
    if samples {
        entries.push(entry(
            32,
            wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        ));
    }
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(fragment),
        entries: &entries,
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(fragment),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let mut attributes: Vec<_> = (0..vectors)
        .map(|index| wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: index as u64 * 16,
            shader_location: index as u32,
        })
        .collect();
    if integer {
        attributes.push(wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Uint32,
            offset: vectors as u64 * 16,
            shader_location: vectors as u32,
        });
    }
    let buffers = [wgpu::VertexBufferLayout {
        array_stride: vectors as u64 * 16 + u64::from(integer) * 4,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &attributes,
    }];
    let render = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(fragment),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &vertex_module,
            entry_point: Some(vertex),
            buffers: &buffers[..usize::from(!attributes.is_empty())],
            compilation_options: Default::default(),
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: &fragment_module,
            entry_point: Some(fragment),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    Pipeline {
        render,
        layout,
        textures,
        samples,
    }
}
