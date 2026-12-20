use super::Input;
use std::collections::BTreeMap;
use std::fs::File;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

pub(super) const SPILL_MIN_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpillStep {
    Open,
    Write,
    Read,
    Shrink,
    Thread,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpillFailure {
    pub step: SpillStep,
    pub kind: std::io::ErrorKind,
    pub os_error: Option<i32>,
}

impl SpillFailure {
    pub(super) fn new(step: SpillStep, error: &std::io::Error) -> Self {
        Self {
            step,
            kind: error.kind(),
            os_error: error.raw_os_error(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct SpillConfig {
    pub dir: PathBuf,
    pub retry_after: std::time::Duration,
}

impl Default for SpillConfig {
    fn default() -> Self {
        Self {
            dir: default_dir(),
            retry_after: std::time::Duration::from_secs(30),
        }
    }
}

pub(super) struct Arena {
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    id: u64,
    dir: PathBuf,
    budget: u64,
    file: OnceLock<File>,
    space: Mutex<Space>,
}

#[derive(Default)]
struct Space {
    holes: BTreeMap<u64, u64>,
    end: u64,
    used: u64,
    file_len: u64,
    denied: u64,
    freed: bool,
}

pub(super) struct Extent {
    arena: Arc<Arena>,
    offset: u64,
    len: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ArenaUse {
    pub(super) used: u64,
    pub(super) file: u64,
    pub(super) denied: u64,
}

impl Arena {
    pub(super) fn new(dir: PathBuf, budget: u64) -> Arc<Self> {
        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        static NEXT_ARENA: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Arc::new(Self {
            #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
            id: NEXT_ARENA.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            dir,
            budget,
            file: OnceLock::new(),
            space: Mutex::new(Space::default()),
        })
    }

    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    pub(super) fn open(&self) -> Result<&File, SpillFailure> {
        if let Some(file) = self.file.get() {
            return Ok(file);
        }
        let file = create(&self.dir).map_err(|error| SpillFailure::new(SpillStep::Open, &error))?;
        Ok(self.file.get_or_init(|| file))
    }

    fn space(&self) -> MutexGuard<'_, Space> {
        self.space.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub(super) fn usage(&self) -> ArenaUse {
        let space = self.space();
        ArenaUse {
            used: space.used,
            file: space.file_len,
            denied: space.denied,
        }
    }

    pub(super) fn wants_shrink(&self) -> bool {
        let space = self.space();
        space.end < space.file_len
    }

    pub(super) fn shrink(&self) -> Result<(), SpillFailure> {
        let target = {
            let space = self.space();
            if space.end >= space.file_len {
                return Ok(());
            }
            space.end
        };
        let Some(file) = self.file.get() else {
            return Ok(());
        };
        file.set_len(target)
            .map_err(|error| SpillFailure::new(SpillStep::Shrink, &error))?;
        self.space().file_len = target;
        Ok(())
    }

    pub(super) fn take_freed(&self) -> bool {
        std::mem::take(&mut self.space().freed)
    }

    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    fn wrote(&self, end: u64) {
        let mut space = self.space();
        space.file_len = space.file_len.max(end);
    }

    fn reserve(self: &Arc<Self>, len: u64) -> Option<Extent> {
        let mut space = self.space();
        let hole = space
            .holes
            .iter()
            .filter(|(_, size)| **size >= len)
            .min_by_key(|(offset, size)| (**size, **offset))
            .map(|(offset, size)| (*offset, *size));
        let offset = match hole {
            Some((offset, size)) => {
                space.holes.remove(&offset);
                if size > len {
                    space.holes.insert(offset + len, size - len);
                }
                offset
            }
            None if space.end.saturating_add(len) <= self.budget => {
                let offset = space.end;
                space.end += len;
                offset
            }
            None => {
                if space.used.saturating_add(len) <= self.budget {
                    space.denied += 1;
                }
                return None;
            }
        };
        space.used += len;
        Some(Extent {
            arena: Arc::clone(self),
            offset,
            len,
        })
    }

    fn free(&self, offset: u64, len: u64) {
        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        aqua_media::blob::forget((self.id, offset));
        let mut space = self.space();
        space.used -= len;
        space.freed = true;
        let (mut start, mut size) = (offset, len);
        let before = space
            .holes
            .range(..start)
            .next_back()
            .map(|(offset, size)| (*offset, *size))
            .filter(|(offset, size)| offset + size == start);
        if let Some((offset, before)) = before {
            space.holes.remove(&offset);
            start = offset;
            size += before;
        }
        if let Some(after) = space.holes.remove(&(start + size)) {
            size += after;
        }
        if start + size != space.end {
            space.holes.insert(start, size);
            return;
        }
        space.end = start;
    }
}

impl Drop for Extent {
    fn drop(&mut self) {
        self.arena.free(self.offset, self.len);
    }
}

#[derive(Clone)]
struct Place {
    arena: Arc<Arena>,
    offset: u64,
    len: u64,
}

impl Extent {
    fn place(&self) -> Place {
        Place {
            arena: Arc::clone(&self.arena),
            offset: self.offset,
            len: self.len,
        }
    }
}

impl Place {
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    fn write(&self, bytes: &[u8]) -> Result<(), SpillFailure> {
        aqua_media::blob::keep((self.arena.id, self.offset), bytes)
            .map_err(|error| SpillFailure::new(SpillStep::Write, &error))
    }

    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    async fn read(&self) -> std::io::Result<Arc<[u8]>> {
        aqua_media::blob::read((self.arena.id, self.offset))
            .await
            .map(Arc::from)
    }

    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    fn write(&self, bytes: &[u8]) -> Result<(), SpillFailure> {
        let file = self.arena.open()?;
        let written = write_at(file, bytes, self.offset);
        self.arena.wrote(self.offset + self.len);
        written.map_err(|error| SpillFailure::new(SpillStep::Write, &error))
    }

    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    fn read(&self) -> std::io::Result<Arc<[u8]>> {
        let len = usize::try_from(self.len).expect("invariant: an extent holds an in-memory file");
        let file = self
            .arena
            .file
            .get()
            .expect("invariant: a spilled extent was written to an open arena");
        let mut bytes: Arc<[u8]> = std::iter::repeat_n(0u8, len).collect();
        read_at(
            file,
            Arc::get_mut(&mut bytes).expect("invariant: a freshly collected Arc is unique"),
            self.offset,
        )?;
        Ok(bytes)
    }
}

#[cfg(unix)]
fn write_at(file: &File, bytes: &[u8], offset: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, bytes, offset)
}

#[cfg(unix)]
fn read_at(file: &File, bytes: &mut [u8], offset: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, bytes, offset)
}

#[cfg(windows)]
fn write_at(file: &File, mut bytes: &[u8], mut offset: u64) -> std::io::Result<()> {
    while !bytes.is_empty() {
        match std::os::windows::fs::FileExt::seek_write(file, bytes, offset)? {
            0 => return Err(std::io::ErrorKind::WriteZero.into()),
            written => {
                bytes = &bytes[written..];
                offset += written as u64;
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
fn read_at(file: &File, mut bytes: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    while !bytes.is_empty() {
        match std::os::windows::fs::FileExt::seek_read(file, bytes, offset)? {
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            read => {
                bytes = &mut bytes[read..];
                offset += read as u64;
            }
        }
    }
    Ok(())
}

pub(super) struct Encoded {
    pending_bytes: usize,
    storage: Mutex<Storage>,
}

enum Location {
    Memory(Input),
    Spilled(Place),
}

enum Storage {
    File(Arc<tempfile::NamedTempFile>),
    Held(Arc<[u8]>),
    Spilling { bytes: Arc<[u8]>, extent: Extent },
    Spilled(Extent),
}

impl Encoded {
    pub(super) fn file(file: Arc<tempfile::NamedTempFile>) -> Arc<Self> {
        Arc::new(Self {
            pending_bytes: 0,
            storage: Mutex::new(Storage::File(file)),
        })
    }

    pub(super) fn held(bytes: Arc<[u8]>) -> Arc<Self> {
        Arc::new(Self {
            pending_bytes: bytes.len(),
            storage: Mutex::new(Storage::Held(bytes)),
        })
    }

    pub(super) fn pending_bytes(&self) -> usize {
        self.pending_bytes
    }

    fn storage(&self) -> MutexGuard<'_, Storage> {
        self.storage
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    pub(super) fn holds(&self, bytes: &Arc<[u8]>) -> bool {
        match &*self.storage() {
            Storage::Held(held) | Storage::Spilling { bytes: held, .. } => Arc::ptr_eq(held, bytes),
            Storage::Spilled(_) | Storage::File(_) => false,
        }
    }

    pub(super) fn memory_bytes(&self) -> u64 {
        match &*self.storage() {
            Storage::Held(_) | Storage::Spilling { .. } => self.pending_bytes as u64,
            Storage::Spilled(_) | Storage::File(_) => 0,
        }
    }

    pub(super) fn spillable(&self) -> bool {
        matches!(&*self.storage(), Storage::Held(bytes) if bytes.len() >= SPILL_MIN_BYTES)
    }

    pub(super) fn begin_spill(&self, arena: &Arc<Arena>) -> bool {
        let mut storage = self.storage();
        let bytes = match &*storage {
            Storage::Held(bytes) => Arc::clone(bytes),
            Storage::File(_) | Storage::Spilling { .. } | Storage::Spilled(_) => {
                unreachable!("invariant: only a held source begins spilling")
            }
        };
        let Some(extent) = arena.reserve(self.pending_bytes as u64) else {
            return false;
        };
        *storage = Storage::Spilling { bytes, extent };
        true
    }

    pub(super) fn ready(&self) -> Option<Input> {
        match &*self.storage() {
            Storage::File(file) => Some(Input::File(Arc::clone(file))),
            Storage::Held(bytes) | Storage::Spilling { bytes, .. } => {
                Some(Input::Resident(Arc::clone(bytes)))
            }
            Storage::Spilled(_) => None,
        }
    }

    pub(super) fn abandon_spill(&self) {
        let mut storage = self.storage();
        let bytes = match &*storage {
            Storage::Spilling { bytes, .. } => Arc::clone(bytes),
            Storage::File(_) | Storage::Held(_) | Storage::Spilled(_) => {
                unreachable!("invariant: only a spilling source is abandoned")
            }
        };
        *storage = Storage::Held(bytes);
    }

    pub(super) fn finish_spill(&self) -> Result<(), SpillFailure> {
        let (bytes, place) = match &*self.storage() {
            Storage::Spilling { bytes, extent } => (Arc::clone(bytes), extent.place()),
            Storage::File(_) | Storage::Held(_) | Storage::Spilled(_) => {
                unreachable!("invariant: only a spilling source finishes spilling")
            }
        };
        let written = place.write(&bytes);
        let mut storage = self.storage();
        let state = std::mem::replace(&mut *storage, Storage::Held(Arc::clone(&bytes)));
        let Storage::Spilling { extent, .. } = state else {
            unreachable!("invariant: only the spill thread leaves Spilling");
        };
        written.map(|()| *storage = Storage::Spilled(extent))
    }

    fn location(&self) -> Location {
        match &*self.storage() {
            Storage::File(file) => Location::Memory(Input::File(Arc::clone(file))),
            Storage::Held(bytes) | Storage::Spilling { bytes, .. } => {
                Location::Memory(Input::Resident(Arc::clone(bytes)))
            }
            Storage::Spilled(extent) => Location::Spilled(extent.place()),
        }
    }

    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    pub(super) fn read(&self) -> Result<Input, SpillFailure> {
        match self.location() {
            Location::Memory(input) => Ok(input),
            Location::Spilled(place) => place
                .read()
                .map(Input::Resident)
                .map_err(|error| SpillFailure::new(SpillStep::Read, &error)),
        }
    }

    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    pub(super) async fn read(&self) -> Result<Input, SpillFailure> {
        match self.location() {
            Location::Memory(input) => Ok(input),
            Location::Spilled(place) => place
                .read()
                .await
                .map(Input::Resident)
                .map_err(|error| SpillFailure::new(SpillStep::Read, &error)),
        }
    }
}

#[cfg(windows)]
fn create(dir: &std::path::Path) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x0000_0002;
    const ATTEMPTS: u32 = 16;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut attempt = 0;
    loop {
        let name = format!(
            "aqua-spill-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let created = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .attributes(FILE_ATTRIBUTE_HIDDEN)
            .open(dir.join(name));
        match created {
            Err(error)
                if error.kind() == std::io::ErrorKind::AlreadyExists && attempt < ATTEMPTS =>
            {
                attempt += 1;
            }
            created => return created,
        }
    }
}

#[cfg(not(any(windows, all(target_arch = "wasm32", target_os = "unknown"))))]
fn create(dir: &std::path::Path) -> std::io::Result<File> {
    tempfile::tempfile_in(dir)
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub(super) fn default_dir() -> PathBuf {
    PathBuf::new()
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub(super) fn default_dir() -> PathBuf {
    #[cfg(target_os = "linux")]
    let dir = std::env::var_os("TMPDIR").map_or_else(|| PathBuf::from("/var/tmp"), PathBuf::from);
    #[cfg(not(target_os = "linux"))]
    let dir = std::env::temp_dir();
    dir
}

#[cfg(test)]
#[path = "../../tests/images/spill.rs"]
mod tests;
