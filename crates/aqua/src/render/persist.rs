use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

use aqua_fonts_system::{default_fallback_index_path, read_cache_file, write_cache_file};
use aqua_text::style::{FontFamily, FontWeight};
use aqua_text::{SharedFonts, TextStyle};

#[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
const PIPELINE_CACHE: &str = "pipelines-d3d11.cache";
#[cfg(target_os = "linux")]
const PIPELINE_CACHE: &str = "pipelines-vulkan.cache";
#[cfg(target_vendor = "apple")]
const PIPELINE_CACHE: &str = "pipelines-metal.cache";

fn cache_root() -> Option<PathBuf> {
    default_fallback_index_path().and_then(|path| path.parent().map(PathBuf::from))
}

#[must_use]
pub fn pipeline_cache_path() -> Option<PathBuf> {
    cache_root().map(|root| root.join(PIPELINE_CACHE))
}

#[must_use]
pub fn load_pipeline_cache() -> Option<Vec<u8>> {
    pipeline_cache_path()
        .and_then(read_cache_file)
        .filter(|bytes| !bytes.is_empty())
}

#[derive(Debug, thiserror::Error)]
pub enum CacheWriteError {
    #[error("writing the cache {} failed: {source}", path.display())]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("starting the writer of the cache {} failed: {source}", path.display())]
    Spawn {
        path: PathBuf,
        source: std::io::Error,
    },
}

fn write_cache(path: &Path, bytes: &[u8]) -> Result<(), CacheWriteError> {
    write_cache_file(path, bytes).map_err(|source| CacheWriteError::Write {
        path: path.to_owned(),
        source,
    })
}

#[derive(Debug)]
enum Blob {
    Settled,
    Queued(Vec<u8>),
    Writing,
    Unwritten(Vec<u8>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Worker {
    Needed,
    NotNeeded,
}

impl Blob {
    fn offered(self, changed: Option<Vec<u8>>) -> (Self, Worker) {
        match (self, changed) {
            (Blob::Settled | Blob::Unwritten(_), Some(bytes)) | (Blob::Unwritten(bytes), None) => {
                (Blob::Queued(bytes), Worker::Needed)
            }
            (Blob::Queued(_) | Blob::Writing, Some(bytes)) => {
                (Blob::Queued(bytes), Worker::NotNeeded)
            }
            (unchanged, None) => (unchanged, Worker::NotNeeded),
        }
    }
}

#[derive(Debug)]
struct CacheFile {
    path: PathBuf,
    blob: Mutex<Blob>,
}

impl CacheFile {
    fn blob(&self) -> MutexGuard<'_, Blob> {
        self.blob.lock().unwrap_or_else(|_| {
            panic!(
                "invariant: nothing panics while holding the state of the cache {}",
                self.path.display()
            )
        })
    }

    fn offer(&self, changed: Option<Vec<u8>>) -> Worker {
        let mut blob = self.blob();
        let (next, worker) = std::mem::replace(&mut *blob, Blob::Settled).offered(changed);
        *blob = next;
        worker
    }

    fn take_queued(&self) -> Vec<u8> {
        match std::mem::replace(&mut *self.blob(), Blob::Writing) {
            Blob::Queued(bytes) => bytes,
            Blob::Settled | Blob::Writing | Blob::Unwritten(_) => unreachable!(
                "invariant: a writer of the cache {} starts with a queued blob",
                self.path.display()
            ),
        }
    }

    fn finish(&self, bytes: Vec<u8>, written: Result<(), CacheWriteError>) -> Option<Vec<u8>> {
        let mut blob = self.blob();
        match std::mem::replace(&mut *blob, Blob::Writing) {
            Blob::Queued(newer) => Some(newer),
            Blob::Writing => {
                *blob = match written {
                    Ok(()) => Blob::Settled,
                    Err(_) => Blob::Unwritten(bytes),
                };
                None
            }
            Blob::Settled | Blob::Unwritten(_) => unreachable!(
                "invariant: the cache {} has one writer at a time",
                self.path.display()
            ),
        }
    }

    fn write_queued(&self) {
        let mut next = Some(self.take_queued());
        while let Some(bytes) = next {
            let written = write_cache(&self.path, &bytes);
            if let Err(error) = &written {
                eprintln!("aqua: {error}");
            }
            next = self.finish(bytes, written);
        }
    }
}

#[derive(Debug)]
pub struct CacheWriter {
    file: Option<Arc<CacheFile>>,
    worker: Option<JoinHandle<()>>,
}

impl CacheWriter {
    #[must_use]
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            file: path.map(|path| {
                Arc::new(CacheFile {
                    path,
                    blob: Mutex::new(Blob::Settled),
                })
            }),
            worker: None,
        }
    }

    pub fn save(&mut self, changed: Option<Vec<u8>>) {
        if let Some(file) = self.file.clone()
            && file.offer(changed) == Worker::Needed
        {
            self.start(file);
        }
    }

    pub fn flush(&mut self) {
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        }
    }

    fn start(&mut self, file: Arc<CacheFile>) {
        self.flush();
        let writing = file.clone();
        let worker = std::thread::Builder::new()
            .name("aqua-cache".into())
            .spawn(move || writing.write_queued());
        match worker {
            Ok(worker) => self.worker = Some(worker),
            Err(source) => {
                let error = CacheWriteError::Spawn {
                    path: file.path.clone(),
                    source,
                };
                eprintln!("aqua: {error}");
                let unwritten = file.take_queued();
                file.finish(unwritten, Err(error));
            }
        }
    }
}

impl Drop for CacheWriter {
    fn drop(&mut self) {
        self.flush();
    }
}

#[derive(Debug, Default)]
pub struct SerializedPipelines {
    revision: u64,
}

impl SerializedPipelines {
    pub fn changed(
        &mut self,
        revision: u64,
        serialize: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Option<Vec<u8>> {
        if revision == self.revision {
            return None;
        }
        let bytes = serialize()?;
        self.revision = revision;
        Some(bytes)
    }
}

pub fn attach_fallback_index(fonts: &SharedFonts) {
    let persisted = default_fallback_index_path().and_then(read_cache_file);
    fonts.lock().use_fallback_index(persisted.as_deref());
}

#[must_use]
pub fn fallback_index_writer() -> CacheWriter {
    CacheWriter::new(default_fallback_index_path())
}

pub fn save_fallback_index(fonts: &SharedFonts) -> Result<bool, CacheWriteError> {
    let snapshot = fonts.lock().fallback_index_snapshot();
    let Some(bytes) = snapshot else {
        return Ok(false);
    };
    match default_fallback_index_path() {
        Some(path) => write_cache(&path, &bytes).map(|()| true),
        None => Ok(false),
    }
}

#[must_use]
pub fn prewarm_styles() -> Vec<TextStyle> {
    [
        (FontFamily::SansSerif, FontWeight::NORMAL),
        (FontFamily::SansSerif, FontWeight::MEDIUM),
        (FontFamily::SansSerif, FontWeight(600)),
        (FontFamily::SansSerif, FontWeight::BOLD),
        (FontFamily::Monospace, FontWeight::NORMAL),
        (FontFamily::Monospace, FontWeight::BOLD),
    ]
    .into_iter()
    .map(|(family, weight)| TextStyle {
        families: vec![family],
        weight,
        ..TextStyle::default()
    })
    .collect()
}

pub fn spawn_prewarm(fonts: SharedFonts, styles: Vec<TextStyle>) -> Option<JoinHandle<usize>> {
    let manager = fonts.clone();
    let worker = std::thread::Builder::new()
        .name("aqua-prewarm".into())
        .spawn(move || {
            let started = std::time::Instant::now();
            fonts.finish_system_preload();
            let jobs = fonts.lock().prewarm_jobs(&styles);
            let queued = jobs.len();
            let installed = jobs
                .into_iter()
                .filter_map(aqua_text::PrewarmJob::build)
                .filter(|entry| fonts.lock().install_prewarmed(entry.clone()))
                .count();
            if let Err(error) = save_fallback_index(&fonts) {
                eprintln!("aqua: {error}");
            }
            if crate::profile::enabled() {
                crate::native::startup_mark(&format!(
                    "prewarm_done queued={queued} installed={installed} ms={:.1}",
                    started.elapsed().as_secs_f64() * 1000.0
                ));
            }
            installed
        });
    match worker {
        Ok(worker) => Some(worker),
        Err(error) => {
            manager.lock().prewarm_failed(error);
            None
        }
    }
}

pub fn start_text_services(fonts: &SharedFonts) -> Option<JoinHandle<usize>> {
    attach_fallback_index(fonts);
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    {
        fonts.lock().prefetch_system_fonts();
        spawn_prewarm(fonts.clone(), prewarm_styles())
    }
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    {
        None
    }
}
