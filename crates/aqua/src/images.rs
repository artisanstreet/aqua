use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

use aqua_core::{ImageId, ImageRef, RawId};
use aqua_media::decode::animation::{decode_animation, stored::Animation, AnimationBudget};

static NEXT_IMAGE_INDEX: AtomicU32 = AtomicU32::new(0x8000_0000);

mod host;
mod monochrome;
mod playback;
mod residency;
mod spill;
pub use host::ManagedUiApp;
use aqua_media::decode::animation::stream::Preview;
use aqua_media::decode::Detail;
pub use aqua_media::decode::{DecodedImage, MediaError};
pub use monochrome::MonochromeImage;
use playback::Stream;
pub use spill::{SpillConfig, SpillFailure, SpillStep};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageAssetError {
    OverBudget,
    Decode(String),
    Upload(String),
    Worker(String),
    Spill(SpillFailure),
}

impl std::fmt::Display for ImageAssetError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "image asset: {self:?}")
    }
}
impl std::error::Error for ImageAssetError {}

#[derive(Clone, Copy, Debug)]
pub struct ImageAssetBudget {
    pub animation_reserve: u64,
    pub decoded_bytes: u64,
    pub pending_bytes: usize,
    pub images: usize,
    pub workers: usize,
    pub gpu_bytes: u64,
    pub gpu_images: usize,
    pub spilled_bytes: u64,
}
impl Default for ImageAssetBudget {
    fn default() -> Self {
        Self {
            animation_reserve: 0,
            decoded_bytes: 128 * 1024 * 1024,
            pending_bytes: 64 * 1024 * 1024,
            images: 512,
            workers: 4,
            gpu_bytes: 128 * 1024 * 1024,
            gpu_images: 64,
            spilled_bytes: 512 * 1024 * 1024,
        }
    }
}
impl ImageAssetBudget {
    pub fn editor() -> Self {
        Self {
            animation_reserve: 128 * 1024 * 1024,
            decoded_bytes: 16 * 1024 * 1024,
            pending_bytes: 16 * 1024 * 1024,
            images: 96,
            workers: 4,
            gpu_bytes: 32 * 1024 * 1024,
            gpu_images: 32,
            spilled_bytes: 128 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageStatus {
    Pending,
    Ready { width: u32, height: u32 },
    Failed(ImageAssetError),
    Cancelled,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImageAssetStats {
    pub images: usize,
    pub decoded_bytes: u64,
    pub pending_bytes: usize,
    pub workers: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImageMemory {
    pub images: usize,
    pub retired: usize,
    pub decoded_bytes: u64,
    pub pending_bytes: usize,
    pub encoded_bytes: u64,
    pub spilled_bytes: u64,
    pub spill_file_bytes: u64,
    pub spill_denied: u64,
    pub spill_failures: u64,
    pub last_spill_failure: Option<SpillFailure>,
}

#[derive(Clone)]
pub struct ImageAssets {
    state: Arc<Mutex<State>>,
    observers: Rc<RefCell<Observers>>,
    subscribers: Arc<Mutex<Subscribers>>,
}

#[derive(Clone)]
pub struct ImageHandle {
    lease: Arc<Lease>,
}

#[derive(Debug)]
pub struct VideoSurface {
    image: ImageHandle,
}

#[derive(Debug, thiserror::Error)]
pub enum ReplaceFrameError {
    #[error("video surface {id:?} is no longer available")]
    Unavailable { id: ImageId },
    #[error("video surface {id:?} failed to upload")]
    Upload {
        id: ImageId,
        #[source]
        source: ImageAssetError,
    },
    #[error("video surface {id:?} needs {expected:?} pixels, received {actual:?}")]
    Dimensions {
        id: ImageId,
        expected: (u32, u32),
        actual: (u32, u32),
    },
}

#[derive(Clone)]
pub struct WeakImageHandle {
    lease: Weak<Lease>,
}

#[derive(Default)]
struct Subscribers {
    next: u64,
    callbacks: HashMap<u64, crate::mailbox::Wake>,
}

pub struct ImageSubscription {
    id: u64,
    subscribers: Weak<Mutex<Subscribers>>,
}

impl Drop for ImageSubscription {
    fn drop(&mut self) {
        if let Some(subscribers) = self.subscribers.upgrade() {
            subscribers
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .callbacks
                .remove(&self.id);
        }
    }
}

struct Observer {
    alive: Rc<Cell<bool>>,
    handle: Weak<Lease>,
    last: ImageStatus,
    update: Box<dyn FnMut(ImageStatus) -> bool>,
}
#[derive(Default)]
struct Observers {
    entries: Vec<Observer>,
}

struct Lease {
    id: ImageId,
    state: Weak<Mutex<State>>,
}

#[derive(Clone)]
enum Data {
    Still(Arc<DecodedImage>),
    VideoFrame {
        image: Arc<DecodedImage>,
        sequence: usize,
    },
    Monochrome(Arc<MonochromeImage>),
    Animation(Arc<Animation>),
    Stream(Arc<Stream>),
}

impl Data {
    fn animation(animation: Animation) -> Self {
        if animation.frames().len() == 1 {
            Self::Still(Arc::new(animation.first().clone()))
        } else {
            Self::Animation(Arc::new(animation))
        }
    }

    fn animation_bytes(&self) -> u64 {
        match self {
            Self::VideoFrame { .. } => self.bytes(),
            Self::Animation(animation) => animation.bytes(),
            Self::Stream(stream) => stream.bytes(),
            Self::Still(_) | Self::Monochrome(_) => 0,
        }
    }

    fn is_opaque(&self) -> bool {
        let opaque = |image: &DecodedImage| {
            image
                .pixels()
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[3] == 255)
        };
        match self {
            Self::Still(image) | Self::VideoFrame { image, .. } => opaque(image),
            Self::Monochrome(image) => {
                let (width, height) = image.dimensions();
                (0..height).all(|y| {
                    (0..width).all(|x| image.pixel_at(x, y).is_some_and(|pixel| pixel[3] == 255))
                })
            }
            Self::Stream(_) => false,
            Self::Animation(animation) => animation.frames().iter().all(|frame| frame.is_opaque()),
        }
    }

    fn bytes(&self) -> u64 {
        match self {
            Self::Still(image) | Self::VideoFrame { image, .. } => image.pixels().len() as u64,
            Self::Monochrome(image) => image.bytes() as u64,
            Self::Animation(animation) => animation.bytes(),
            Self::Stream(stream) => stream.bytes(),
        }
    }
    fn dimensions(&self, frame: usize) -> (u32, u32) {
        let image = match self {
            Self::Still(image) | Self::VideoFrame { image, .. } => image.as_ref(),
            Self::Monochrome(image) => return image.dimensions(),
            Self::Stream(stream) => stream.poster().as_ref(),
            Self::Animation(animation) => return animation.frames()[frame].dimensions(),
        };
        (image.width(), image.height())
    }
    fn rgba(&self, frame: usize) -> Arc<[u8]> {
        match self {
            Self::Still(image) | Self::VideoFrame { image, .. } => image.shared_pixels(),
            Self::Monochrome(image) => image.expand_arc(image.ink),
            Self::Animation(animation) => animation.frames()[frame].rgba(),
            Self::Stream(stream) => Arc::from(stream.poster().pixels()),
        }
    }
}

enum Phase {
    Pending,
    Ready { data: Data, opaque: OnceLock<bool> },
    Retired,
    Failed(ImageAssetError),
}
struct Retention {
    encoded: Arc<spill::Encoded>,
    start_decoder: fn(&Arc<Mutex<State>>),
    width: u32,
    height: u32,
    opaque: bool,
    source: Option<(u32, u32)>,
}
struct Slot {
    generation: u32,
    phase: Option<Phase>,
    preview: bool,
    detail: Detail,
    retention: Option<Retention>,
    ready_at: Option<web_time::Instant>,
}
struct Decoded {
    data: Data,
    source: Option<(u32, u32)>,
}
const RETIRE_MIN_BYTES: u64 = 256 * 1024;
pub(crate) const RETIRE_IDLE: std::time::Duration = std::time::Duration::from_secs(2);
#[derive(Clone)]
enum Input {
    Resident(Arc<[u8]>),
    File(Arc<tempfile::NamedTempFile>),
}

enum Load {
    Ready(Input),
    Disk,
}
struct DecodeJob {
    id: ImageId,
    encoded: Arc<spill::Encoded>,
    load: Load,
    preview: bool,
    detail: Detail,
    _guard: Option<Box<dyn Send>>,
}

#[cfg(test)]
static TEST_SERIAL: Mutex<()> = Mutex::new(());
#[cfg(test)]
type DecodeStarted = Arc<dyn Fn(ImageId) + Send + Sync>;
#[cfg(test)]
type SpillStarted = Arc<dyn Fn() + Send + Sync>;
#[cfg(test)]
static SPILL_WAITING: std::sync::LazyLock<Mutex<Option<SpillStarted>>> =
    std::sync::LazyLock::new(|| Mutex::new(None));
#[cfg(test)]
static SPILL_STARTED: std::sync::LazyLock<Mutex<Option<SpillStarted>>> =
    std::sync::LazyLock::new(|| Mutex::new(None));
#[cfg(test)]
static DECODE_STARTED: std::sync::LazyLock<Mutex<Option<DecodeStarted>>> =
    std::sync::LazyLock::new(|| Mutex::new(None));

#[derive(Clone, Copy, PartialEq, Eq)]
enum Admission {
    Strict,
    Adaptive,
}

struct State {
    admission: Admission,
    decoding_bytes: usize,
    queue: VecDeque<DecodeJob>,
    slots: HashMap<u32, Slot>,
    free: Vec<u32>,
    budget: ImageAssetBudget,
    stats: ImageAssetStats,
    animation_bytes: u64,
    revision: u64,
    wake: Option<crate::mailbox::Wake>,
    fonts: Option<aqua_text::SharedFonts>,
    spiller: Spiller,
    sources: HashMap<usize, Weak<spill::Encoded>>,
    revive_deferred: bool,
}

enum SpillerPhase {
    Idle,
    Running,
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    Waiting(std::thread::Thread),
    Backoff {
        until: web_time::Instant,
    },
}

struct Spiller {
    arena: Arc<spill::Arena>,
    retry_after: std::time::Duration,
    queue: VecDeque<Weak<spill::Encoded>>,
    phase: SpillerPhase,
    failures: u64,
    last_failure: Option<SpillFailure>,
}

impl Drop for Spiller {
    fn drop(&mut self) {
        #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
        if let SpillerPhase::Waiting(thread) = &self.phase {
            thread.unpark();
        }
    }
}

impl Spiller {
    fn record(&mut self, failure: SpillFailure) {
        self.failures += 1;
        self.last_failure = Some(failure);
    }
    fn abandon_queue(&mut self) {
        self.queue
            .drain(..)
            .filter_map(|queued| queued.upgrade())
            .for_each(|encoded| encoded.abandon_spill());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Extent {
    source: (u32, u32),
    decoded: (u32, u32),
}

fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(|error| error.into_inner())
}

impl State {
    fn pressure(&self) -> bool {
        self.admission == Admission::Adaptive
            && (self.stats.decoded_bytes > self.budget.decoded_bytes
                || self.stats.images > self.budget.images)
    }

    fn dequeue(&mut self) -> Option<DecodeJob> {
        let job = self.queue.front()?;
        let bytes = self
            .decoding_bytes
            .saturating_add(job.encoded.pending_bytes());
        if self.admission == Admission::Adaptive
            && self.decoding_bytes > 0
            && bytes > self.budget.pending_bytes
        {
            return None;
        }
        self.decoding_bytes = bytes;
        self.queue.pop_front()
    }

    fn fits(&self, data: &Data) -> bool {
        if self.admission == Admission::Adaptive {
            return true;
        }
        let total = self.stats.decoded_bytes.saturating_add(data.bytes());
        let animated = self.animation_bytes.saturating_add(data.animation_bytes());
        total.saturating_sub(animated.min(self.budget.animation_reserve))
            <= self.budget.decoded_bytes
    }

    fn remove_data(&mut self, data: &Data) {
        self.stats.decoded_bytes -= data.bytes();
        self.animation_bytes -= data.animation_bytes();
    }

    fn encoded_retained(&self) -> impl Iterator<Item = &Arc<spill::Encoded>> {
        let mut seen = std::collections::HashSet::new();
        self.slots
            .values()
            .filter_map(|slot| slot.retention.as_ref())
            .map(|retention| &retention.encoded)
            .filter(move |encoded| seen.insert(Arc::as_ptr(encoded)))
    }
    fn encoded_for(&mut self, bytes: Arc<[u8]>) -> Arc<spill::Encoded> {
        let key = Arc::as_ptr(&bytes).cast::<u8>() as usize;
        if let Some(encoded) = self
            .sources
            .get(&key)
            .and_then(Weak::upgrade)
            .filter(|encoded| encoded.holds(&bytes))
        {
            return encoded;
        }
        if self.sources.len() >= 2 * self.stats.images.max(16) {
            self.sources.retain(|_, encoded| encoded.strong_count() > 0);
        }
        let encoded = spill::Encoded::held(bytes);
        self.sources.insert(key, Arc::downgrade(&encoded));
        encoded
    }
    fn slot(&self, id: ImageId) -> Option<&Slot> {
        self.slots
            .get(&id.raw().index)
            .filter(|slot| slot.generation == id.raw().generation && slot.phase.is_some())
    }
    fn slot_mut(&mut self, id: ImageId) -> Option<&mut Slot> {
        self.slots
            .get_mut(&id.raw().index)
            .filter(|slot| slot.generation == id.raw().generation && slot.phase.is_some())
    }
    fn allocate(&mut self, phase: Phase, preview: bool) -> Result<ImageId, ImageAssetError> {
        if self.admission == Admission::Strict && self.stats.images >= self.budget.images {
            return Err(ImageAssetError::OverBudget);
        }
        let index = match self.free.pop() {
            Some(index) => index,
            None => {
                let index = NEXT_IMAGE_INDEX
                    .try_update(Ordering::Relaxed, Ordering::Relaxed, |index| {
                        index.checked_add(1).filter(|next| *next != u32::MAX)
                    })
                    .map_err(|_| ImageAssetError::OverBudget)?;
                self.slots.insert(
                    index,
                    Slot {
                        generation: 0,
                        phase: None,
                        preview: false,
                        detail: Detail::STANDARD,
                        retention: None,
                        ready_at: None,
                    },
                );
                index
            }
        };
        let slot = self.slots.get_mut(&index).unwrap();
        slot.phase = Some(phase);
        slot.preview = preview;
        slot.detail = Detail::STANDARD;
        slot.retention = None;
        self.stats.images += 1;
        self.revision = self.revision.wrapping_add(1);
        Ok(ImageId::from_raw(RawId {
            index,
            generation: slot.generation,
        }))
    }
    fn release(&mut self, id: ImageId) -> Option<crate::mailbox::Wake> {
        let phase = self.slot_mut(id)?.phase.take()?;
        if let Some(position) = self.queue.iter().position(|job| job.id == id) {
            let job = self.queue.remove(position).unwrap();
            self.stats.pending_bytes -= job.encoded.pending_bytes();
        }

        if let Phase::Ready { data, .. } = phase {
            self.remove_data(&data);
        }
        self.stats.images -= 1;
        let slot = self.slots.get_mut(&id.raw().index).unwrap();
        slot.retention = None;
        if slot.generation < aqua_core::scene::LAYER_MAX_GENERATION {
            slot.generation += 1;
            self.free.push(id.raw().index);
        }
        self.revision = self.revision.wrapping_add(1);
        self.wake.clone()
    }
}

impl Default for ImageAssets {
    fn default() -> Self {
        Self::new(ImageAssetBudget::default())
    }
}

impl ImageAssets {
    pub fn set_fonts(&self, fonts: aqua_text::SharedFonts) {
        lock(&self.state).fonts = Some(fonts);
    }
    pub fn new(budget: ImageAssetBudget) -> Self {
        Self::spilling_to(budget, SpillConfig::default())
    }
    pub fn adaptive(budget: ImageAssetBudget) -> Self {
        Self::with_policy(budget, SpillConfig::default(), Admission::Adaptive)
    }
    pub fn spilling_to(budget: ImageAssetBudget, spill: SpillConfig) -> Self {
        Self::with_policy(budget, spill, Admission::Strict)
    }
    fn with_policy(budget: ImageAssetBudget, spill: SpillConfig, admission: Admission) -> Self {
        let subscribers = Arc::new(Mutex::new(Subscribers::default()));
        let weak = Arc::downgrade(&subscribers);
        let wake: crate::mailbox::Wake = Arc::new(move || {
            if let Some(subscribers) = weak.upgrade() {
                let callbacks: Vec<_> = subscribers
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .callbacks
                    .values()
                    .cloned()
                    .collect();
                for callback in callbacks {
                    callback();
                }
            }
        });
        Self {
            subscribers,
            observers: Rc::new(RefCell::new(Observers::default())),
            state: Arc::new(Mutex::new(State {
                admission,
                decoding_bytes: 0,
                queue: VecDeque::new(),
                slots: HashMap::new(),
                free: Vec::new(),
                budget,
                stats: ImageAssetStats::default(),
                animation_bytes: 0,
                revision: 0,
                wake: Some(wake),
                fonts: None,
                spiller: Spiller {
                    arena: spill::Arena::new(spill.dir, budget.spilled_bytes),
                    retry_after: spill.retry_after,
                    queue: VecDeque::new(),
                    phase: SpillerPhase::Idle,
                    failures: 0,
                    last_failure: None,
                },
                sources: HashMap::new(),
                revive_deferred: false,
            })),
        }
    }
    pub fn status(
        &self,
        scope: &aqua_reactive::Scope,
        image: &ImageHandle,
    ) -> aqua_reactive::ReadSignal<ImageStatus> {
        let initial = image.status();
        let (read, write) = scope.signal(initial.clone());
        let alive = Rc::new(Cell::new(true));
        let cleanup = alive.clone();
        scope.on_cleanup(move || cleanup.set(false));
        self.observers.borrow_mut().entries.push(Observer {
            alive,
            handle: Arc::downgrade(&image.lease),
            last: initial,
            update: Box::new(move |status| write.try_set(status).is_ok()),
        });
        read
    }

    pub fn flush_notifications(&self) {
        let entries = std::mem::take(&mut self.observers.borrow_mut().entries);
        let mut retained = Vec::new();
        for mut observer in entries {
            if !observer.alive.get() {
                continue;
            }
            let Some(lease) = observer.handle.upgrade() else {
                (observer.update)(ImageStatus::Cancelled);
                continue;
            };
            let status = ImageHandle { lease }.status();
            if status != observer.last {
                observer.last = status.clone();
                if !(observer.update)(status) {
                    continue;
                }
            }
            if observer.alive.get() {
                retained.push(observer);
            }
        }
        self.observers.borrow_mut().entries.extend(retained);
    }

    pub fn stats(&self) -> ImageAssetStats {
        lock(&self.state).stats
    }
    pub fn memory(&self) -> ImageMemory {
        let state = lock(&self.state);
        let arena = state.spiller.arena.usage();
        let resident: u64 = state
            .encoded_retained()
            .map(|encoded| encoded.memory_bytes())
            .sum();
        ImageMemory {
            images: state.stats.images,
            retired: state
                .slots
                .values()
                .filter(|slot| matches!(slot.phase, Some(Phase::Retired)))
                .count(),
            decoded_bytes: state.stats.decoded_bytes,
            pending_bytes: state.stats.pending_bytes,
            encoded_bytes: resident,
            spilled_bytes: arena.used,
            spill_file_bytes: arena.file,
            spill_denied: arena.denied,
            spill_failures: state.spiller.failures,
            last_spill_failure: state.spiller.last_failure,
        }
    }
    pub fn insert(&self, image: DecodedImage) -> Result<ImageHandle, ImageAssetError> {
        self.insert_ready(Data::Still(Arc::new(image)))
    }
    pub fn insert_video_frame(&self, image: DecodedImage) -> Result<ImageHandle, ImageAssetError> {
        self.insert_ready(Data::VideoFrame {
            image: Arc::new(image),
            sequence: 0,
        })
    }
    pub fn video_surface(&self, poster: DecodedImage) -> Result<VideoSurface, ImageAssetError> {
        self.insert_video_frame(poster)
            .map(|image| VideoSurface { image })
    }
    pub fn insert_monochrome(
        &self,
        image: MonochromeImage,
    ) -> Result<ImageHandle, ImageAssetError> {
        self.insert_ready(Data::Monochrome(Arc::new(image)))
    }
    fn insert_ready(&self, data: Data) -> Result<ImageHandle, ImageAssetError> {
        let bytes = data.bytes();
        let animation_bytes = data.animation_bytes();
        let (id, wake) = {
            let mut state = lock(&self.state);
            if !state.fits(&data) {
                return Err(ImageAssetError::OverBudget);
            }
            let id = state.allocate(
                Phase::Ready {
                    data,
                    opaque: OnceLock::new(),
                },
                false,
            )?;
            state.stats.decoded_bytes += bytes;
            state.animation_bytes += animation_bytes;
            (id, state.wake.clone())
        };
        if let Some(wake) = wake {
            wake();
        }
        Ok(ImageHandle {
            lease: Arc::new(Lease {
                id,
                state: Arc::downgrade(&self.state),
            }),
        })
    }
    pub fn decode(&self, encoded: impl Into<Arc<[u8]>>) -> Result<ImageHandle, ImageAssetError> {
        self.enqueue(Input::Resident(encoded.into()), false, None)
    }
    pub fn decode_preview(
        &self,
        encoded: impl Into<Arc<[u8]>>,
    ) -> Result<ImageHandle, ImageAssetError> {
        self.enqueue(Input::Resident(encoded.into()), true, None)
    }
    pub fn decode_preview_with_guard(
        &self,
        encoded: impl Into<Arc<[u8]>>,
        guard: impl Send + 'static,
    ) -> Result<ImageHandle, ImageAssetError> {
        self.enqueue(Input::Resident(encoded.into()), true, Some(Box::new(guard)))
    }
    pub fn decode_preview_file_with_guard(
        &self,
        file: impl Into<Arc<tempfile::NamedTempFile>>,
        guard: impl Send + 'static,
    ) -> Result<ImageHandle, ImageAssetError> {
        self.enqueue(Input::File(file.into()), true, Some(Box::new(guard)))
    }
    fn enqueue(
        &self,
        input: Input,
        preview: bool,
        guard: Option<Box<dyn Send>>,
    ) -> Result<ImageHandle, ImageAssetError> {
        let (id, start_worker) = {
            let mut state = lock(&self.state);
            let encoded = match &input {
                Input::Resident(bytes) => state.encoded_for(Arc::clone(bytes)),
                Input::File(file) => spill::Encoded::file(Arc::clone(file)),
            };
            if state.budget.workers == 0
                || (state.admission == Admission::Strict
                    && state
                        .stats
                        .pending_bytes
                        .saturating_add(encoded.pending_bytes())
                        > state.budget.pending_bytes)
            {
                return Err(ImageAssetError::OverBudget);
            }
            let id = state.allocate(Phase::Pending, preview)?;
            state.stats.pending_bytes += encoded.pending_bytes();
            let load = Load::Ready(input);
            state.queue.push_back(DecodeJob {
                id,
                encoded,
                load,
                preview,
                detail: Detail::STANDARD,
                _guard: guard,
            });
            let start = state.stats.workers < state.budget.workers;
            if start {
                state.stats.workers += 1;
            }
            (id, start)
        };
        if start_worker {
            spawn_worker(&self.state);
        }
        Ok(ImageHandle {
            lease: Arc::new(Lease {
                id,
                state: Arc::downgrade(&self.state),
            }),
        })
    }
    fn ready(&self, id: ImageId) -> Option<Data> {
        match &lock(&self.state).slot(id)?.phase {
            Some(Phase::Ready { data, .. }) => Some(data.clone()),
            _ => None,
        }
    }
    fn has_data(&self, id: ImageId) -> bool {
        lock(&self.state).slot(id).is_some_and(|slot| {
            matches!(slot.phase, Some(Phase::Ready { .. } | Phase::Retired))
                || (matches!(slot.phase, Some(Phase::Pending)) && slot.retention.is_some())
        })
    }
    fn retire(&self, id: ImageId) {
        let mut state = lock(&self.state);
        let pressure = state.pressure();
        let Some(slot) = state.slot_mut(id) else {
            return;
        };
        let retired = match (&slot.phase, &slot.retention) {
            (
                Some(Phase::Ready {
                    data: data @ Data::Still(_),
                    ..
                }),
                Some(_),
            ) if pressure || data.bytes() >= RETIRE_MIN_BYTES => Some(data.bytes()),
            _ => None,
        };
        if let Some(bytes) = retired {
            slot.phase = Some(Phase::Retired);
            state.stats.decoded_bytes -= bytes;
        }
    }
    fn spill_offscreen(&self, keep: &std::collections::HashSet<ImageId>) {
        let mut state = lock(&self.state);
        match state.spiller.phase {
            #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
            SpillerPhase::Waiting(_) => return,
            SpillerPhase::Backoff { until } if web_time::Instant::now() < until => return,
            SpillerPhase::Backoff { .. } => state.spiller.phase = SpillerPhase::Idle,
            SpillerPhase::Idle | SpillerPhase::Running => {}
        }
        state.spiller.arena.take_freed();
        let nothing_to_spill = state.spiller.queue.is_empty()
            && !state.spiller.arena.wants_shrink()
            && !state.slots.values().any(|slot| {
                matches!(slot.phase, Some(Phase::Retired))
                    && slot
                        .retention
                        .as_ref()
                        .is_some_and(|retention| retention.encoded.spillable())
            });
        if nothing_to_spill {
            return;
        }
        let kept: std::collections::HashSet<*const spill::Encoded> = keep
            .iter()
            .filter_map(|id| state.slot(*id)?.retention.as_ref())
            .map(|retention| Arc::as_ptr(&retention.encoded))
            .collect();
        state.spiller.queue.retain(|queued| match queued.upgrade() {
            Some(encoded) if kept.contains(&Arc::as_ptr(&encoded)) => {
                encoded.abandon_spill();
                false
            }
            Some(_) => true,
            None => false,
        });
        let mut seen = std::collections::HashSet::new();
        let candidates: Vec<Arc<spill::Encoded>> = state
            .slots
            .values()
            .filter(|slot| matches!(slot.phase, Some(Phase::Retired)))
            .filter_map(|slot| slot.retention.as_ref())
            .map(|retention| &retention.encoded)
            .filter(|encoded| {
                let source = Arc::as_ptr(encoded);
                !kept.contains(&source) && seen.insert(source) && encoded.spillable()
            })
            .cloned()
            .collect();
        let arena = Arc::clone(&state.spiller.arena);
        for encoded in candidates {
            if encoded.begin_spill(&arena) {
                state.spiller.queue.push_back(Arc::downgrade(&encoded));
            }
        }
        let work = !state.spiller.queue.is_empty() || arena.wants_shrink();
        if work && matches!(state.spiller.phase, SpillerPhase::Idle) {
            state.spiller.phase = SpillerPhase::Running;
            drop(state);
            spawn_spiller(&self.state);
        }
    }
    fn retire_idle(&self, keep: &std::collections::HashSet<ImageId>, idle: std::time::Duration) {
        let candidates: Vec<ImageId> = {
            let state = lock(&self.state);
            state
                .slots
                .iter()
                .filter(|(_, slot)| {
                    matches!(
                        slot.phase,
                        Some(Phase::Ready {
                            data: Data::Still(_),
                            ..
                        })
                    ) && slot.retention.is_some()
                        && (state.pressure()
                            || slot.ready_at.is_some_and(|at| at.elapsed() >= idle))
                })
                .map(|(index, slot)| {
                    ImageId::from_raw(RawId {
                        index: *index,
                        generation: slot.generation,
                    })
                })
                .filter(|id| !keep.contains(id))
                .collect()
        };
        candidates.into_iter().for_each(|id| self.retire(id));
        self.spill_offscreen(keep);
    }
    fn revive(&self, id: ImageId, detail: Detail) {
        self.redecode(id, detail, false);
    }
    fn redetail(&self, id: ImageId, detail: Detail) {
        self.redecode(id, detail, true);
    }
    fn redecode(&self, id: ImageId, detail: Detail, replace_ready: bool) {
        let start_decoder = {
            let mut state = lock(&self.state);
            let room = state
                .budget
                .pending_bytes
                .saturating_sub(state.stats.pending_bytes);
            let single = state.admission == Admission::Adaptive && state.stats.pending_bytes == 0;
            let Some(slot) = state.slot_mut(id) else {
                return;
            };
            let Some(retention) = &slot.retention else {
                return;
            };
            let unchanged = retention
                .source
                .is_none_or(|source| detail.fit(source) == (retention.width, retention.height));
            let released = match &slot.phase {
                Some(Phase::Retired) if !(replace_ready && unchanged) => 0,
                Some(Phase::Ready { data, .. }) if replace_ready && slot.preview && !unchanged => {
                    data.bytes()
                }
                _ => return,
            };
            let encoded = Arc::clone(&retention.encoded);
            let start_decoder = retention.start_decoder;
            let load = match encoded.ready() {
                Some(input) => Load::Ready(input),
                None if single || encoded.pending_bytes() <= room => Load::Disk,
                None => {
                    state.revive_deferred = true;
                    return;
                }
            };
            let preview = slot.preview;
            slot.phase = Some(Phase::Pending);
            slot.detail = detail;
            state.stats.decoded_bytes -= released;
            state.stats.pending_bytes += encoded.pending_bytes();
            state.queue.push_back(DecodeJob {
                id,
                encoded,
                load,
                preview,
                detail,
                _guard: None,
            });
            let start = state.stats.workers < state.budget.workers;
            if start {
                state.stats.workers += 1;
            }
            start.then_some(start_decoder)
        };
        if let Some(start_decoder) = start_decoder {
            start_decoder(&self.state);
        }
    }
    fn snapshot(&self, id: ImageId) -> (Option<Extent>, Option<Data>) {
        let state = lock(&self.state);
        let Some(slot) = state.slot(id) else {
            return (None, None);
        };
        let extent = slot
            .retention
            .as_ref()
            .filter(|_| slot.preview)
            .and_then(|retention| {
                Some(Extent {
                    source: retention.source?,
                    decoded: (retention.width, retention.height),
                })
            });
        let data = match &slot.phase {
            Some(Phase::Ready { data, .. }) => Some(data.clone()),
            _ => None,
        };
        (extent, data)
    }
    fn is_preview(&self, id: ImageId) -> bool {
        lock(&self.state).slot(id).is_some_and(|slot| slot.preview)
    }
    fn policy(&self) -> (Admission, ImageAssetBudget) {
        let state = lock(&self.state);
        (state.admission, state.budget)
    }
    pub fn subscribe(&self, wake: crate::mailbox::Wake) -> ImageSubscription {
        let mut subscribers = self
            .subscribers
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let id = subscribers.next;
        subscribers.next = subscribers
            .next
            .checked_add(1)
            .expect("image subscription identity exhausted");
        subscribers.callbacks.insert(id, wake);
        ImageSubscription {
            id,
            subscribers: Arc::downgrade(&self.subscribers),
        }
    }
    fn fail(&self, id: ImageId, error: ImageAssetError) {
        let wake = {
            let mut state = lock(&self.state);
            if let Some(slot) = state.slot_mut(id)
                && let Some(Phase::Ready { data, .. }) = slot.phase.replace(Phase::Failed(error))
            {
                state.remove_data(&data);
                state.revision = state.revision.wrapping_add(1);
            }
            state.wake.clone()
        };
        if let Some(wake) = wake {
            wake();
        }
    }
}

fn decode_failure(error: MediaError) -> ImageAssetError {
    match error {
        MediaError::OverBudget => ImageAssetError::OverBudget,
        other => ImageAssetError::Decode(other.to_string()),
    }
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn spawn_worker(shared: &Arc<Mutex<State>>) {
    let weak = Arc::downgrade(shared);
    let worker = std::thread::Builder::new()
        .name("aqua-image-decode".into())
        .spawn(move || decode_worker(weak));
    if let Err(error) = worker {
        let wake = {
            let mut state = lock(shared);
            state.stats.workers -= 1;
            while let Some(job) = state.queue.pop_front() {
                state.stats.pending_bytes -= job.encoded.pending_bytes();
                if let Some(slot) = state.slot_mut(job.id) {
                    slot.phase = Some(Phase::Failed(ImageAssetError::Worker(error.to_string())));
                }
            }
            state.wake.clone()
        };
        if let Some(wake) = wake {
            wake();
        }
    }
}

struct NextJob {
    job: DecodeJob,
    admission: Admission,
    budget: u64,
    fonts: Option<aqua_text::SharedFonts>,
}

fn next_job(weak: &Weak<Mutex<State>>) -> Option<NextJob> {
    let shared = weak.upgrade()?;
    let mut state = lock(&shared);
    let Some(job) = state.dequeue() else {
        state.stats.workers -= 1;
        return None;
    };
    let budget = match state.admission {
        Admission::Strict => state.budget.decoded_bytes,
        Admission::Adaptive => aqua_media::decode::still::MAX_DETAIL_PIXELS * 4,
    };
    Some(NextJob {
        job,
        admission: state.admission,
        budget,
        fonts: state.fonts.clone(),
    })
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn job_input(weak: &Weak<Mutex<State>>, next: NextJob) -> Option<(NextJob, Input)> {
    let loaded = match &next.job.load {
        Load::Ready(input) => Ok(input.clone()),
        Load::Disk => next.job.encoded.read(),
    };
    accept(weak, next, loaded)
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
async fn job_input(weak: &Weak<Mutex<State>>, next: NextJob) -> Option<(NextJob, Input)> {
    let loaded = match &next.job.load {
        Load::Ready(input) => Ok(input.clone()),
        Load::Disk => next.job.encoded.read().await,
    };
    accept(weak, next, loaded)
}

fn accept(
    weak: &Weak<Mutex<State>>,
    next: NextJob,
    loaded: Result<Input, SpillFailure>,
) -> Option<(NextJob, Input)> {
    match loaded {
        Ok(input) => {
            #[cfg(test)]
            announce_decode(next.job.id);
            Some((next, input))
        }
        Err(failure) => {
            finish(
                weak,
                next.job,
                Err(ImageAssetError::Spill(failure)),
                Some(failure),
            );
            None
        }
    }
}

#[cfg(test)]
fn announce_decode(id: ImageId) {
    let callback = DECODE_STARTED
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    if let Some(callback) = callback {
        callback(id);
    }
}

fn finish(
    weak: &Weak<Mutex<State>>,
    job: DecodeJob,
    result: Result<Decoded, ImageAssetError>,
    spill_failure: Option<SpillFailure>,
) {
    if let Some(shared) = weak.upgrade() {
        if let Some(failure) = spill_failure {
            lock(&shared).spiller.record(failure);
        }
        complete(&shared, job.id, job.encoded, result);
    }
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn decode_worker(weak: Weak<Mutex<State>>) {
    while let Some(next) = next_job(&weak) {
        let Some((next, input)) = job_input(&weak, next) else {
            continue;
        };
        let result = decode_input(
            input,
            &next.job,
            next.admission,
            next.budget,
            next.fonts.as_ref(),
        );
        finish(&weak, next.job, result, None);
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn spawn_worker(shared: &Arc<Mutex<State>>) {
    wasm_bindgen_futures::spawn_local(browser_worker(Arc::downgrade(shared)));
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
async fn browser_worker(weak: Weak<Mutex<State>>) {
    loop {
        let yielded = aqua_media::decode::browser::yield_now().await;
        let Some(next) = next_job(&weak) else {
            return;
        };
        if let Err(error) = yielded {
            finish(
                &weak,
                next.job,
                Err(ImageAssetError::Worker(error.to_string())),
                None,
            );
            continue;
        }
        let Some((next, input)) = job_input(&weak, next).await else {
            continue;
        };
        let result = decode_in_browser(input, &next).await;
        finish(&weak, next.job, result, None);
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
async fn decode_in_browser(input: Input, next: &NextJob) -> Result<Decoded, ImageAssetError> {
    use aqua_media::decode::browser::{self, Extent, Plan, Sequence};
    let decode_rust = |input| {
        decode_input(
            input,
            &next.job,
            next.admission,
            next.budget,
            next.fonts.as_ref(),
        )
    };
    let bytes = match &input {
        Input::Resident(bytes) => Arc::clone(bytes),
        Input::File(_) => return decode_rust(input),
    };
    let extent = match next.job.preview {
        true => Extent::Detail(next.job.detail),
        false => Extent::Whole,
    };
    let still = |still: aqua_media::decode::Still| Decoded {
        source: match extent {
            Extent::Detail(_) => Some(still.source),
            Extent::Whole => None,
        },
        data: Data::Still(Arc::new(still.image)),
    };
    match browser::plan(&bytes) {
        Plan::Still(_) => browser::still(&bytes, extent, next.budget)
            .await
            .map(still)
            .map_err(decode_failure),
        Plan::Sequence => match browser::sequence(
            bytes,
            extent,
            AnimationBudget {
                max_bytes: next.budget.min(64 * 1024 * 1024),
                ..Default::default()
            },
        )
        .await
        .map_err(decode_failure)?
        {
            Sequence::Animated(animation) => Ok(Decoded {
                data: Data::animation(animation.into()),
                source: None,
            }),
            Sequence::Streaming(stream) => Ok(Decoded {
                data: Data::Stream(Arc::new(Stream::Browser(stream))),
                source: None,
            }),
            Sequence::Poster(poster) => Ok(still(poster)),
            Sequence::Rust => decode_rust(input),
        },
        Plan::Rust => decode_rust(input),
    }
}

fn decode_input(
    input: Input,
    job: &DecodeJob,
    admission: Admission,
    budget: u64,
    fonts: Option<&aqua_text::SharedFonts>,
) -> Result<Decoded, ImageAssetError> {
    use aqua_media::decode::{self, ReaderFormat};
    use std::io::{BufReader, Read};
    let whole = |data| Decoded { data, source: None };
    let still = |still: decode::Still| Decoded {
        data: Data::Still(Arc::new(still.image)),
        source: Some(still.source),
    };
    let animation = |preview| {
        whole(match preview {
            Preview::Streaming(stream) => Data::Stream(playback::stream(stream)),
            Preview::Short(animation) => Data::animation(animation.into()),
        })
    };
    let encoded = match input {
        Input::Resident(bytes) => bytes,
        Input::File(file) => {
            let source = file.reopen().map_err(|error| {
                ImageAssetError::Spill(SpillFailure::new(SpillStep::Open, &error))
            })?;
            let mut reader = BufReader::new(source);
            match decode::reader_format(&mut reader).map_err(decode_failure)? {
                ReaderFormat::Still(format) => {
                    return decode::still::decode_still_reader(reader, format, job.detail, budget)
                        .map(still)
                        .map_err(decode_failure);
                }
                ReaderFormat::Animation(format) => {
                    return Preview::open_file(format, move || file.reopen())
                        .map(animation)
                        .map_err(decode_failure);
                }
                ReaderFormat::Buffered => {
                    let mut bytes = Vec::new();
                    reader.read_to_end(&mut bytes).map_err(|error| {
                        ImageAssetError::Spill(SpillFailure::new(SpillStep::Read, &error))
                    })?;
                    bytes.into()
                }
            }
        }
    };
    if decode::is_svg(&encoded) {
        let source = match fonts {
            Some(fonts) => aqua_text::svg::outline_text(&encoded, &mut fonts.lock()),
            None => std::borrow::Cow::Borrowed(&encoded[..]),
        };
        if job.preview && admission == Admission::Adaptive {
            decode::decode_svg_preview(&source, job.detail)
                .map(still)
                .map_err(decode_failure)
        } else {
            decode::decode_svg(&source, budget)
                .map(|image| whole(Data::Still(Arc::new(image))))
                .map_err(decode_failure)
        }
    } else if job.preview && !decode::animation::is_animated(&encoded) {
        decode::decode_still(&encoded, job.detail, budget)
            .map(still)
            .map_err(decode_failure)
    } else if job.preview {
        Preview::open(encoded)
            .map(animation)
            .map_err(decode_failure)
    } else {
        decode_animation(
            &encoded,
            AnimationBudget {
                max_bytes: budget.min(64 * 1024 * 1024),
                ..Default::default()
            },
        )
        .map(|animation| whole(Data::animation(animation.into())))
        .map_err(decode_failure)
    }
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn spawn_spiller(shared: &Arc<Mutex<State>>) {
    let weak = Arc::downgrade(shared);
    let spiller = std::thread::Builder::new()
        .name("aqua-image-spill".into())
        .spawn(move || {
            let failure = loop {
                let Some(shared) = weak.upgrade() else {
                    return;
                };
                let arena = Arc::clone(&lock(&shared).spiller.arena);
                if let Err(failure) = arena.shrink() {
                    break failure;
                }
                let mut state = lock(&shared);
                let next = state.spiller.queue.pop_front();
                let Some(next) = next else {
                    if arena.wants_shrink() {
                        continue;
                    }
                    state.spiller.phase = SpillerPhase::Idle;
                    let wake = arena.take_freed().then(|| state.wake.clone()).flatten();
                    drop(state);
                    drop(shared);
                    if let Some(wake) = wake {
                        wake();
                    }
                    return;
                };
                drop(state);
                drop(shared);
                let Some(encoded) = next.upgrade() else {
                    continue;
                };
                #[cfg(test)]
                let callback = SPILL_STARTED
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .clone();
                #[cfg(test)]
                if let Some(callback) = callback {
                    callback();
                }
                if let Err(failure) = encoded.finish_spill() {
                    break failure;
                }
            };
            let Some(shared) = weak.upgrade() else {
                return;
            };
            let until = {
                let mut state = lock(&shared);
                state.spiller.record(failure);
                state.spiller.abandon_queue();
                state.spiller.phase = SpillerPhase::Waiting(std::thread::current());
                web_time::Instant::now() + state.spiller.retry_after
            };
            drop(shared);
            #[cfg(test)]
            let callback = SPILL_WAITING
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone();
            #[cfg(test)]
            if let Some(callback) = callback {
                callback();
            }
            while let Some(left) = until.checked_duration_since(web_time::Instant::now()) {
                if weak.strong_count() == 0 {
                    return;
                }
                std::thread::park_timeout(left);
            }
            let Some(shared) = weak.upgrade() else {
                return;
            };
            let wake = {
                let mut state = lock(&shared);
                state.spiller.phase = SpillerPhase::Idle;
                state.wake.clone()
            };
            if let Some(wake) = wake {
                wake();
            }
        });
    if let Err(error) = spiller {
        let mut state = lock(shared);
        state.spiller.abandon_queue();
        state
            .spiller
            .record(SpillFailure::new(SpillStep::Thread, &error));
        state.spiller.phase = SpillerPhase::Backoff {
            until: web_time::Instant::now() + state.spiller.retry_after,
        };
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn spawn_spiller(shared: &Arc<Mutex<State>>) {
    wasm_bindgen_futures::spawn_local(browser_spiller(Arc::downgrade(shared)));
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
async fn browser_spiller(weak: Weak<Mutex<State>>) {
    loop {
        let yielded = aqua_media::decode::browser::yield_now().await;
        let Some(shared) = weak.upgrade() else {
            return;
        };
        let spilled = match yielded {
            Err(error) => Err(SpillFailure::new(
                SpillStep::Thread,
                &std::io::Error::other(error.to_string()),
            )),
            Ok(()) => {
                let next = lock(&shared).spiller.queue.pop_front();
                let Some(next) = next else {
                    let wake = {
                        let mut state = lock(&shared);
                        state.spiller.phase = SpillerPhase::Idle;
                        let freed = state.spiller.arena.take_freed();
                        freed.then(|| state.wake.clone()).flatten()
                    };
                    if let Some(wake) = wake {
                        wake();
                    }
                    return;
                };
                next.upgrade()
                    .map_or(Ok(()), |encoded| encoded.finish_spill())
            }
        };
        if let Err(failure) = spilled {
            let mut state = lock(&shared);
            state.spiller.record(failure);
            state.spiller.abandon_queue();
            state.spiller.phase = SpillerPhase::Backoff {
                until: web_time::Instant::now() + state.spiller.retry_after,
            };
            return;
        }
    }
}

fn complete(
    shared: &Mutex<State>,
    id: ImageId,
    encoded: Arc<spill::Encoded>,
    result: Result<Decoded, ImageAssetError>,
) {
    let len = encoded.pending_bytes();
    let mut encoded = Some(encoded);
    let opaque = result
        .as_ref()
        .is_ok_and(|decoded| decoded.data.is_opaque());
    let wake = {
        let mut state = lock(shared);
        state.stats.pending_bytes -= len;
        state.decoding_bytes -= len;
        let revive = std::mem::take(&mut state.revive_deferred);
        let result = result.and_then(|decoded| {
            if state.fits(&decoded.data) {
                Ok(decoded)
            } else {
                Err(ImageAssetError::OverBudget)
            }
        });
        if state.slot(id).is_some() {
            let retention = match &result {
                Ok(Decoded {
                    data: Data::Still(image),
                    source,
                }) => Some(Retention {
                    start_decoder: spawn_worker,
                    encoded: encoded
                        .take()
                        .expect("invariant: a finished decode owns its source once"),
                    width: image.width(),
                    height: image.height(),
                    opaque,
                    source: *source,
                }),
                _ => None,
            };
            let phase = match result {
                Ok(decoded) => {
                    state.stats.decoded_bytes += decoded.data.bytes();
                    state.animation_bytes += decoded.data.animation_bytes();
                    Phase::Ready {
                        data: decoded.data,
                        opaque: OnceLock::from(opaque),
                    }
                }
                Err(error) => Phase::Failed(error),
            };
            let slot = state.slot_mut(id).unwrap();
            slot.phase = Some(phase);
            slot.retention = retention;
            slot.ready_at = Some(web_time::Instant::now());
            state.revision = state.revision.wrapping_add(1);
        }
        drop(encoded);
        let freed = state.spiller.arena.take_freed();
        (state.slot(id).is_some() || revive || freed)
            .then(|| state.wake.clone())
            .flatten()
    };
    if let Some(wake) = wake {
        wake();
    }
}

impl VideoSurface {
    pub fn image(&self) -> ImageHandle {
        self.image.clone()
    }

    pub fn replace(&mut self, frame: DecodedImage) -> Result<(), ReplaceFrameError> {
        let id = self.image.id();
        let shared = self
            .image
            .lease
            .state
            .upgrade()
            .ok_or(ReplaceFrameError::Unavailable { id })?;
        let wake = {
            let mut state = lock(&shared);
            match state.slot_mut(id).and_then(|slot| slot.phase.as_mut()) {
                Some(Phase::Ready {
                    data: Data::VideoFrame { image, sequence },
                    opaque,
                }) => {
                    let expected = (image.width(), image.height());
                    let actual = (frame.width(), frame.height());
                    if actual != expected {
                        return Err(ReplaceFrameError::Dimensions {
                            id,
                            expected,
                            actual,
                        });
                    }
                    *image = Arc::new(frame);
                    *sequence = sequence.wrapping_add(1);
                    *opaque = OnceLock::new();
                }
                Some(Phase::Failed(source)) => {
                    return Err(ReplaceFrameError::Upload {
                        id,
                        source: source.clone(),
                    });
                }
                None => return Err(ReplaceFrameError::Unavailable { id }),
                Some(Phase::Pending | Phase::Retired | Phase::Ready { .. }) => {
                    unreachable!(
                        "invariant: video surface {id:?} always holds decoded video frames"
                    )
                }
            }
            state.revision = state.revision.wrapping_add(1);
            state.wake.clone()
        };
        if let Some(wake) = wake {
            wake();
        }
        Ok(())
    }
}

impl ImageHandle {
    pub fn id(&self) -> ImageId {
        self.lease.id
    }

    pub fn downgrade(&self) -> WeakImageHandle {
        WeakImageHandle {
            lease: Arc::downgrade(&self.lease),
        }
    }

    pub fn is_animated(&self) -> bool {
        self.lease.state.upgrade().is_some_and(|shared| {
            matches!(
                lock(&shared)
                    .slot(self.id())
                    .and_then(|slot| slot.phase.as_ref()),
                Some(Phase::Ready {
                    data: Data::Animation(_) | Data::Stream(_),
                    ..
                })
            )
        })
    }

    pub fn decoded_bytes(&self) -> Option<u64> {
        let shared = self.lease.state.upgrade()?;
        let state = lock(&shared);
        match state.slot(self.id())?.phase.as_ref()? {
            Phase::Ready { data, .. } => Some(data.bytes()),
            Phase::Retired => state
                .slot(self.id())?
                .retention
                .as_ref()
                .map(|retention| u64::from(retention.width) * u64::from(retention.height) * 4),
            Phase::Pending | Phase::Failed(_) => None,
        }
    }
    pub fn is_opaque(&self) -> Option<bool> {
        let shared = self.lease.state.upgrade()?;
        let state = lock(&shared);
        let slot = state.slot(self.id())?;
        match slot.phase.as_ref()? {
            Phase::Ready { data, opaque } => Some(*opaque.get_or_init(|| data.is_opaque())),
            Phase::Pending | Phase::Retired => {
                slot.retention.as_ref().map(|retention| retention.opaque)
            }
            Phase::Failed(_) => None,
        }
    }
    pub fn cancel(&self) {
        if let Some(state) = self.lease.state.upgrade() {
            let wake = lock(&state).release(self.id());
            if let Some(wake) = wake {
                wake();
            }
        }
    }

    pub fn status(&self) -> ImageStatus {
        let Some(shared) = self.lease.state.upgrade() else {
            return ImageStatus::Cancelled;
        };
        let state = lock(&shared);
        let retention = state
            .slot(self.id())
            .and_then(|slot| slot.retention.as_ref());
        let extent = |retention: Option<&Retention>| match retention {
            Some(retention) => {
                let (width, height) = retention
                    .source
                    .unwrap_or((retention.width, retention.height));
                ImageStatus::Ready { width, height }
            }
            None => ImageStatus::Pending,
        };
        match state.slot(self.id()).and_then(|slot| slot.phase.as_ref()) {
            Some(Phase::Pending | Phase::Retired) => extent(retention),
            Some(Phase::Ready { data, .. }) => match retention {
                Some(retention) => extent(Some(retention)),
                None => {
                    let (width, height) = data.dimensions(0);
                    ImageStatus::Ready { width, height }
                }
            },
            Some(Phase::Failed(error)) => ImageStatus::Failed(error.clone()),
            None => ImageStatus::Cancelled,
        }
    }
}

impl WeakImageHandle {
    pub fn upgrade(&self) -> Option<ImageHandle> {
        let lease = self.lease.upgrade()?;
        let state = lease.state.upgrade()?;
        lock(&state).slot(lease.id)?;
        Some(ImageHandle { lease })
    }
}
impl From<ImageHandle> for ImageRef {
    fn from(handle: ImageHandle) -> Self {
        ImageRef::with_lease(handle.id(), handle.lease)
    }
}
impl std::fmt::Debug for ImageHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("ImageHandle")
            .field(&self.id())
            .field(&self.status())
            .finish()
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            let wake = lock(&state).release(self.id);
            if let Some(wake) = wake {
                wake();
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/images/guard.rs"]
mod guard_tests;

#[cfg(test)]
#[path = "../tests/images/retire.rs"]
mod retire_tests;
