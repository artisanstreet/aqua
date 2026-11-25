use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use naga::back::hlsl;
use naga::back::msl;
use naga::back::spv;
use naga::front::wgsl;
use naga::valid::{Capabilities, ModuleInfo, ValidationFlags, Validator};
use naga::{Module, ResourceBinding, ShaderStage};
use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Spirv,
    Msl,
    HlslSm50,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Vertex,
    Fragment,
    Compute,
}

#[derive(Debug, Error)]
pub enum BuildError {
    #[error("WGSL parse failed for {name}: {message}")]
    Parse { name: String, message: String },
    #[error("WGSL validation failed for {name}: {message}")]
    Validate { name: String, message: String },
    #[error("entry point {entry} not found in {name}")]
    MissingEntry { name: String, entry: String },
    #[error("SPIR-V emission failed for {name}/{entry}: {message}")]
    Spirv {
        name: String,
        entry: String,
        message: String,
    },
    #[error("MSL emission failed for {name}/{entry}: {message}")]
    Msl {
        name: String,
        entry: String,
        message: String,
    },
    #[error("HLSL emission failed for {name}/{entry}: {message}")]
    Hlsl {
        name: String,
        entry: String,
        message: String,
    },
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

pub struct CompiledEntry {
    pub entry: String,
    pub stage: Stage,
    pub bytes: Vec<u8>,
}

fn parse_and_validate(name: &str, source: &str) -> Result<(Module, ModuleInfo), BuildError> {
    let module = wgsl::parse_str(source).map_err(|error| BuildError::Parse {
        name: name.to_owned(),
        message: error.emit_to_string(source),
    })?;
    let capabilities = Capabilities::DUAL_SOURCE_BLENDING | Capabilities::SHADER_FLOAT16;
    let info = Validator::new(ValidationFlags::all(), capabilities)
        .validate(&module)
        .map_err(|error| BuildError::Validate {
            name: name.to_owned(),
            message: error.emit_to_string(source),
        })?;
    Ok((module, info))
}

fn entry_stage(module: &Module, name: &str, entry: &str) -> Result<ShaderStage, BuildError> {
    module
        .entry_points
        .iter()
        .find(|ep| ep.name == entry)
        .map(|ep| ep.stage)
        .ok_or_else(|| BuildError::MissingEntry {
            name: name.to_owned(),
            entry: entry.to_owned(),
        })
}

fn to_stage(stage: ShaderStage) -> Stage {
    match stage {
        ShaderStage::Vertex => Stage::Vertex,
        ShaderStage::Fragment => Stage::Fragment,
        ShaderStage::Compute => Stage::Compute,
        _ => Stage::Fragment,
    }
}

fn msl_resources() -> msl::EntryPointResources {
    let mut resources = BTreeMap::new();
    for b in 0..16u32 {
        resources.insert(
            ResourceBinding { group: 0, binding: b },
            msl::BindTarget {
                buffer: Some(b as u8),
                ..Default::default()
            },
        );
    }
    for t in 0..8u32 {
        resources.insert(
            ResourceBinding {
                group: 0,
                binding: 16 + t,
            },
            msl::BindTarget {
                texture: Some(t as u8),
                ..Default::default()
            },
        );
    }
    for s in 0..16u32 {
        resources.insert(
            ResourceBinding {
                group: 0,
                binding: 32 + s,
            },
            msl::BindTarget {
                sampler: Some(msl::BindSamplerTarget::Resource(s as u8)),
                ..Default::default()
            },
        );
    }
    for u in 0..8u32 {
        resources.insert(
            ResourceBinding {
                group: 0,
                binding: 48 + u,
            },
            msl::BindTarget {
                texture: Some((8 + u) as u8),
                ..Default::default()
            },
        );
    }
    msl::EntryPointResources {
        resources,
        ..Default::default()
    }
}

fn hlsl_binding_map() -> hlsl::BindingMap {
    let mut map = BTreeMap::new();
    for b in 0..16u32 {
        map.insert(
            ResourceBinding { group: 0, binding: b },
            hlsl::BindTarget {
                space: 0,
                register: b,
                binding_array_size: None,
                dynamic_storage_buffer_offsets_index: None,
                restrict_indexing: false,
            },
        );
    }
    for t in 0..8u32 {
        map.insert(
            ResourceBinding {
                group: 0,
                binding: 16 + t,
            },
            hlsl::BindTarget {
                space: 0,
                register: t,
                binding_array_size: None,
                dynamic_storage_buffer_offsets_index: None,
                restrict_indexing: false,
            },
        );
    }
    for s in 0..16u32 {
        map.insert(
            ResourceBinding {
                group: 0,
                binding: 32 + s,
            },
            hlsl::BindTarget {
                space: 0,
                register: s,
                binding_array_size: None,
                dynamic_storage_buffer_offsets_index: None,
                restrict_indexing: false,
            },
        );
    }
    for u in 0..8u32 {
        map.insert(
            ResourceBinding {
                group: 0,
                binding: 48 + u,
            },
            hlsl::BindTarget {
                space: 0,
                register: u,
                binding_array_size: None,
                dynamic_storage_buffer_offsets_index: None,
                restrict_indexing: false,
            },
        );
    }
    map
}

pub fn compile_wgsl(
    name: &str,
    source: &str,
    entry: &str,
    target: Target,
) -> Result<CompiledEntry, BuildError> {
    let (module, info) = parse_and_validate(name, source)?;
    let stage = entry_stage(&module, name, entry)?;

    let bytes = match target {
        Target::Spirv => {
            let options = spv::Options {
                lang_version: (1, 3),
                flags: spv::WriterFlags::LABEL_VARYINGS,
                ..Default::default()
            };
            let pipeline = spv::PipelineOptions {
                shader_stage: stage,
                entry_point: entry.to_owned(),
            };
            let words = spv::write_vec(&module, &info, &options, Some(&pipeline)).map_err(|e| {
                BuildError::Spirv {
                    name: name.to_owned(),
                    entry: entry.to_owned(),
                    message: e.to_string(),
                }
            })?;
            let mut out = Vec::with_capacity(words.len() * 4);
            for w in words {
                out.extend_from_slice(&w.to_le_bytes());
            }
            out
        }
        Target::Msl => {
            let mut per_entry_point_map = BTreeMap::new();
            per_entry_point_map.insert(entry.to_owned(), msl_resources());
            let options = msl::Options {
                lang_version: (2, 4),
                per_entry_point_map,
                ..Default::default()
            };
            let pipeline = msl::PipelineOptions::default();
            let (msl_source, _) =
                msl::write_string(&module, &info, &options, &pipeline).map_err(|e| {
                    BuildError::Msl {
                        name: name.to_owned(),
                        entry: entry.to_owned(),
                        message: e.to_string(),
                    }
                })?;
            msl_source.into_bytes()
        }
        Target::HlslSm50 => {
            let options = hlsl::Options {
                shader_model: hlsl::ShaderModel::V5_0,
                binding_map: hlsl_binding_map(),
                ..Default::default()
            };
            let pipeline = hlsl::PipelineOptions {
                entry_point: Some((stage, entry.to_owned())),
            };
            let mut hlsl_source = String::new();
            let mut writer = hlsl::Writer::new(&mut hlsl_source, &options, &pipeline);
            writer
                .write(&module, &info, None)
                .map_err(|e| BuildError::Hlsl {
                    name: name.to_owned(),
                    entry: entry.to_owned(),
                    message: e.to_string(),
                })?;
            hlsl_source.into_bytes()
        }
    };

    Ok(CompiledEntry {
        entry: entry.to_owned(),
        stage: to_stage(stage),
        bytes,
    })
}

pub fn compile_file(
    path: &Path,
    entry: &str,
    target: Target,
) -> Result<CompiledEntry, BuildError> {
    let source = fs::read_to_string(path).map_err(|source| BuildError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("shader.wgsl");
    compile_wgsl(name, &source, entry, target)
}
