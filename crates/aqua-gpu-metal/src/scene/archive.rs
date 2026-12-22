use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::JoinHandle;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::{NSArray, NSString, NSURL};
use objc2_metal::{
    MTLBinaryArchive, MTLBinaryArchiveDescriptor, MTLComputePipelineDescriptor, MTLDevice,
    MTLPipelineOption, MTLRenderPipelineDescriptor,
};

use super::pipeline::{ComputePipeline, RenderPipeline};
use crate::hal::{describe, Device};

type RawArchive = Retained<ProtocolObject<dyn MTLBinaryArchive>>;

#[derive(Debug, thiserror::Error)]
enum ArchiveError {
    #[error("writing {} failed: {source}", path.display())]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("reading {} failed: {source}", path.display())]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("Metal did not open the archive: {reason}")]
    Open { reason: String },
    #[error("Metal did not add a pipeline to the archive: {reason}")]
    Add { reason: String },
    #[error("Metal did not serialize the archive: {reason}")]
    Serialize { reason: String },
}

struct ArchiveFile(PathBuf);

impl ArchiveFile {
    fn reserve() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "aqua-pipelines-{}-{}.binarchive",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        Self(std::env::temp_dir().join(name))
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn url(&self) -> Retained<NSURL> {
        NSURL::fileURLWithPath(&NSString::from_str(&self.0.to_string_lossy()))
    }
}

impl Drop for ArchiveFile {
    fn drop(&mut self) {
        match std::fs::remove_file(&self.0) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => eprintln!("aqua: removing {} failed: {error}", self.0.display()),
        }
    }
}

enum Source {
    Nothing,
    Saved { raw: RawArchive, _file: ArchiveFile },
}

enum Output {
    Current(Vec<u8>),
    Outdated(Vec<u8>),
    Writing {
        previous: Vec<u8>,
        writer: JoinHandle<Result<Vec<u8>, ArchiveError>>,
        outdated: bool,
    },
    Refused,
}

pub struct Archive {
    source: Source,
    output: Output,
    rewritten: bool,
    revision: u64,
}

pub struct Contents {
    pub render: Vec<Retained<MTLRenderPipelineDescriptor>>,
    pub compute: Option<Retained<MTLComputePipelineDescriptor>>,
}

fn open(device: &Device, bytes: &[u8]) -> Result<Source, ArchiveError> {
    let file = ArchiveFile::reserve();
    std::fs::write(file.path(), bytes).map_err(|source| ArchiveError::Write {
        path: file.path().to_owned(),
        source,
    })?;
    let descriptor = MTLBinaryArchiveDescriptor::new();
    descriptor.setUrl(Some(&file.url()));
    let raw = device
        .raw
        .newBinaryArchiveWithDescriptor_error(&descriptor)
        .map_err(|error| ArchiveError::Open {
            reason: describe(&error),
        })?;
    Ok(Source::Saved { raw, _file: file })
}

struct Job {
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    contents: Contents,
}

unsafe impl Send for Job {}

impl Job {
    fn run(self) -> Result<Vec<u8>, ArchiveError> {
        objc2::rc::autoreleasepool(|_| write(&self.device, &self.contents))
    }
}

fn write(
    device: &ProtocolObject<dyn MTLDevice>,
    contents: &Contents,
) -> Result<Vec<u8>, ArchiveError> {
    let raw = device
        .newBinaryArchiveWithDescriptor_error(&MTLBinaryArchiveDescriptor::new())
        .map_err(|error| ArchiveError::Open {
            reason: describe(&error),
        })?;
    let refused = |error: Retained<objc2_foundation::NSError>| ArchiveError::Add {
        reason: describe(&error),
    };
    contents.render.iter().try_for_each(|descriptor| {
        raw.addRenderPipelineFunctionsWithDescriptor_error(descriptor)
            .map_err(refused)
    })?;
    contents.compute.iter().try_for_each(|descriptor| {
        raw.addComputePipelineFunctionsWithDescriptor_error(descriptor)
            .map_err(refused)
    })?;
    let file = ArchiveFile::reserve();
    raw.serializeToURL_error(&file.url())
        .map_err(|error| ArchiveError::Serialize {
            reason: describe(&error),
        })?;
    std::fs::read(file.path()).map_err(|source| ArchiveError::Read {
        path: file.path().to_owned(),
        source,
    })
}

impl Archive {
    pub fn new(device: &Device, saved: Option<&[u8]>) -> Self {
        if cfg!(target_abi = "sim") {
            return Self {
                source: Source::Nothing,
                output: Output::Refused,
                rewritten: false,
                revision: 0,
            };
        }
        let Some(bytes) = saved.filter(|bytes| !bytes.is_empty()) else {
            return Self {
                source: Source::Nothing,
                output: Output::Outdated(Vec::new()),
                rewritten: false,
                revision: 0,
            };
        };
        let (source, output) = match open(device, bytes) {
            Ok(source) => (source, Output::Current(bytes.to_vec())),
            Err(error) => {
                eprintln!("aqua: the saved Metal pipelines are ignored: {error}");
                (Source::Nothing, Output::Outdated(Vec::new()))
            }
        };
        Self {
            source,
            output,
            rewritten: false,
            revision: 0,
        }
    }

    fn outdate(&mut self) {
        self.output = match std::mem::replace(&mut self.output, Output::Refused) {
            Output::Current(bytes) | Output::Outdated(bytes) => Output::Outdated(bytes),
            Output::Writing {
                previous, writer, ..
            } => Output::Writing {
                previous,
                writer,
                outdated: true,
            },
            Output::Refused => Output::Refused,
        };
    }

    fn settle<T>(&mut self, found: Option<T>) -> Option<T> {
        if found.is_none() || self.rewritten {
            self.outdate();
        }
        found
    }

    pub fn find_render(
        &mut self,
        device: &Device,
        descriptor: &MTLRenderPipelineDescriptor,
    ) -> Option<RenderPipeline> {
        let found = match &self.source {
            Source::Nothing => None,
            Source::Saved { raw, .. } => {
                descriptor.setBinaryArchives(Some(&NSArray::from_retained_slice(
                    std::slice::from_ref(raw),
                )));
                let found = device
                    .raw
                    .newRenderPipelineStateWithDescriptor_options_reflection_error(
                        descriptor,
                        MTLPipelineOption::FailOnBinaryArchiveMiss,
                        None,
                    );
                descriptor.setBinaryArchives(None);
                found.ok()
            }
        };
        self.settle(found)
    }

    pub fn find_compute(
        &mut self,
        device: &Device,
        descriptor: &MTLComputePipelineDescriptor,
    ) -> Option<ComputePipeline> {
        let found = match &self.source {
            Source::Nothing => None,
            Source::Saved { raw, .. } => {
                descriptor.setBinaryArchives(Some(&NSArray::from_retained_slice(
                    std::slice::from_ref(raw),
                )));
                let found = device
                    .raw
                    .newComputePipelineStateWithDescriptor_options_reflection_error(
                        descriptor,
                        MTLPipelineOption::FailOnBinaryArchiveMiss,
                        None,
                    );
                descriptor.setBinaryArchives(None);
                found.ok()
            }
        };
        self.settle(found)
    }

    pub fn outdated(&self) -> bool {
        matches!(self.output, Output::Outdated(_))
    }

    pub fn rewrite(&mut self, device: &Device, contents: Contents) {
        self.output = match std::mem::replace(&mut self.output, Output::Refused) {
            Output::Current(previous) | Output::Outdated(previous) => {
                let job = Job {
                    device: device.raw.clone(),
                    contents,
                };
                self.rewritten = true;
                Output::Writing {
                    previous,
                    writer: std::thread::spawn(move || job.run()),
                    outdated: false,
                }
            }
            settled @ (Output::Writing { .. } | Output::Refused) => settled,
        };
    }

    pub fn collect(&mut self) {
        if matches!(&self.output, Output::Writing { writer, .. } if writer.is_finished()) {
            self.finish();
        }
    }

    pub fn finish(&mut self) {
        self.output = match std::mem::replace(&mut self.output, Output::Refused) {
            Output::Writing {
                writer, outdated, ..
            } => {
                self.revision += 1;
                match (
                    writer
                        .join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
                    outdated,
                ) {
                    (Ok(bytes), false) => Output::Current(bytes),
                    (Ok(bytes), true) => Output::Outdated(bytes),
                    (Err(error), _) => {
                        eprintln!("aqua: the Metal pipelines are not saved: {error}");
                        Output::Refused
                    }
                }
            }
            settled => settled,
        };
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn bytes(&self) -> &[u8] {
        match &self.output {
            Output::Current(bytes)
            | Output::Outdated(bytes)
            | Output::Writing {
                previous: bytes, ..
            } => bytes,
            Output::Refused => &[],
        }
    }
}

impl Drop for Archive {
    fn drop(&mut self) {
        self.finish();
    }
}
