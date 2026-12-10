use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use super::{Arena, SpillConfig, SpillStep};
use crate::images::{
    lock, ImageAssetBudget, ImageAssets, ImageHandle, ImageMemory, ImageStatus, ImageSubscription,
    DECODE_STARTED, SPILL_STARTED, SPILL_WAITING, TEST_SERIAL,
};
use aqua_media::decode::Detail;

const PATIENCE: Duration = Duration::from_secs(10);

fn noise(side: u32, seed: u32) -> Arc<[u8]> {
    let mut state = seed;
    let image = image::RgbaImage::from_fn(side, side, |_, _| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        image::Rgba(state.to_le_bytes())
    });
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    Arc::from(bytes)
}

struct Isolated {
    _serial: std::sync::MutexGuard<'static, ()>,
}

impl Drop for Isolated {
    fn drop(&mut self) {
        *SPILL_STARTED
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = None;
        *DECODE_STARTED
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = None;
        *SPILL_WAITING
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = None;
    }
}

fn isolated() -> Isolated {
    Isolated {
        _serial: TEST_SERIAL
            .lock()
            .unwrap_or_else(|error| error.into_inner()),
    }
}

fn config(dir: &tempfile::TempDir) -> SpillConfig {
    SpillConfig {
        dir: dir.path().to_owned(),
        retry_after: PATIENCE,
    }
}

fn until(what: &str, assets: &ImageAssets, done: impl Fn(&ImageMemory) -> bool) -> ImageMemory {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let memory = assets.memory();
        if done(&memory) {
            return memory;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}: {memory:?}"
        );
        std::thread::yield_now();
    }
}

fn shown(assets: &ImageAssets, encoded: &Arc<[u8]>) -> ImageHandle {
    let handle = assets.decode_preview(Arc::clone(encoded)).unwrap();
    let deadline = Instant::now() + PATIENCE;
    while assets.ready(handle.id()).is_none() {
        assert!(Instant::now() < deadline, "the image never decoded");
        std::thread::yield_now();
    }
    handle
}

fn revived(assets: &ImageAssets, handle: &ImageHandle) -> ImageStatus {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let status = handle.status();
        if assets.ready(handle.id()).is_some() || matches!(status, ImageStatus::Failed(_)) {
            return status;
        }
        assert!(Instant::now() < deadline, "the image never came back");
        std::thread::yield_now();
    }
}

fn offscreen(assets: &ImageAssets, handles: &[&ImageHandle]) {
    for handle in handles {
        assets.retire(handle.id());
    }
    assets.spill_offscreen(&HashSet::new());
}

fn wakes(assets: &ImageAssets) -> (Arc<AtomicUsize>, ImageSubscription) {
    let count = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&count);
    let subscription = assets.subscribe(Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    }));
    (count, subscription)
}

fn woken(count: &AtomicUsize, after: usize, what: &str) {
    let deadline = Instant::now() + PATIENCE;
    while count.load(Ordering::SeqCst) <= after {
        assert!(Instant::now() < deadline, "nothing woke the app {what}");
        std::thread::yield_now();
    }
}

struct Gate {
    reached: mpsc::Receiver<()>,
    open: mpsc::Sender<()>,
}

fn gate() -> (Gate, impl Fn() + Send + Sync + 'static) {
    let (reached, reaching) = mpsc::channel();
    let (open, opened) = mpsc::channel::<()>();
    let opened = Mutex::new(opened);
    let armed = AtomicBool::new(true);
    let hold = move || {
        if armed.swap(false, Ordering::SeqCst) {
            reached.send(()).unwrap();
            opened.lock().unwrap().recv_timeout(PATIENCE).unwrap();
        }
    };
    (
        Gate {
            reached: reaching,
            open,
        },
        hold,
    )
}

impl Gate {
    fn wait(&self, what: &str) {
        self.reached
            .recv_timeout(PATIENCE)
            .unwrap_or_else(|error| panic!("{what} never happened: {error}"));
    }
}

fn hold_spills() -> Gate {
    let (gate, hold) = gate();
    *SPILL_STARTED.lock().unwrap() = Some(Arc::new(hold));
    gate
}

fn hold_waiting() -> Gate {
    let (gate, hold) = gate();
    *SPILL_WAITING.lock().unwrap() = Some(Arc::new(hold));
    gate
}

fn hold_decodes() -> Gate {
    let (gate, hold) = gate();
    *DECODE_STARTED.lock().unwrap() = Some(Arc::new(move |_| hold()));
    gate
}

fn spiller_idle(assets: &ImageAssets) {
    let deadline = Instant::now() + PATIENCE;
    while !matches!(
        lock(&assets.state).spiller.phase,
        crate::images::SpillerPhase::Idle
    ) {
        assert!(Instant::now() < deadline, "the spill thread never went idle");
        std::thread::yield_now();
    }
}

fn spill_file_len(assets: &ImageAssets) -> u64 {
    let state = lock(&assets.state);
    state
        .spiller
        .arena
        .file
        .get()
        .map_or(0, |file| file.metadata().unwrap().len())
}

#[test]
fn a_spilled_image_comes_back_from_disk_pixel_for_pixel() {
    let _isolated = isolated();
    let dir = tempfile::tempdir().unwrap();
    let assets = ImageAssets::spilling_to(ImageAssetBudget::editor(), config(&dir));
    let encoded = noise(400, 7);
    let handle = shown(&assets, &encoded);
    let pixels = assets.ready(handle.id()).unwrap().first().pixels().to_vec();
    let len = encoded.len() as u64;
    drop(encoded);

    offscreen(&assets, &[&handle]);
    let memory = until("the file to move to disk", &assets, |memory| {
        memory.encoded_bytes == 0
    });
    assert_eq!(memory.spilled_bytes, len);

    assets.revive(handle.id(), Detail::STANDARD);
    assert!(matches!(
        revived(&assets, &handle),
        ImageStatus::Ready { .. }
    ));
    assert_eq!(
        assets.ready(handle.id()).unwrap().first().pixels(),
        &pixels[..],
        "the image decoded from disk differs from the original"
    );
    assert_eq!(assets.memory().encoded_bytes, 0);
}

#[test]
fn an_image_revived_from_memory_while_its_file_is_written_still_ends_up_on_disk() {
    let _isolated = isolated();
    let dir = tempfile::tempdir().unwrap();
    let assets = ImageAssets::spilling_to(ImageAssetBudget::editor(), config(&dir));
    let encoded = noise(400, 11);
    let handle = shown(&assets, &encoded);
    let len = encoded.len() as u64;
    drop(encoded);
    let spill = hold_spills();
    let decode = hold_decodes();

    offscreen(&assets, &[&handle]);
    spill.wait("the spill thread picking up the file");
    assets.revive(handle.id(), Detail::STANDARD);
    decode.wait("the revive loading the bytes from memory");
    spill.open.send(()).unwrap();
    until("the file to move to disk", &assets, |memory| {
        memory.encoded_bytes == 0
    });
    decode.open.send(()).unwrap();

    assert!(matches!(
        revived(&assets, &handle),
        ImageStatus::Ready { .. }
    ));
    let memory = assets.memory();
    assert_eq!(
        memory.encoded_bytes, 0,
        "the revived image put its file back in memory"
    );
    assert_eq!(memory.spilled_bytes, len);
}

#[test]
fn a_revive_admitted_from_memory_decodes_those_bytes_even_after_its_file_spills() {
    let _isolated = isolated();
    let dir = tempfile::tempdir().unwrap();
    let assets = ImageAssets::spilling_to(
        ImageAssetBudget {
            workers: 1,
            ..ImageAssetBudget::editor()
        },
        config(&dir),
    );
    let handle = shown(&assets, &noise(400, 43));
    let busy_file = noise(400, 47);
    let spill = hold_spills();
    offscreen(&assets, &[&handle]);
    spill.wait("the spill thread picking up the file");
    let decode = hold_decodes();
    let busy = assets.decode_preview(Arc::clone(&busy_file)).unwrap();
    decode.wait("the only worker starting another decode");

    assets.revive(handle.id(), Detail::STANDARD);
    spill.open.send(()).unwrap();
    until("the file to move to disk", &assets, |memory| {
        memory.spilled_bytes > 0 && memory.encoded_bytes == 0
    });
    lock(&assets.state)
        .spiller
        .arena
        .file
        .get()
        .unwrap()
        .set_len(0)
        .unwrap();
    decode.open.send(()).unwrap();

    revived(&assets, &busy);
    assert!(
        matches!(revived(&assets, &handle), ImageStatus::Ready { .. }),
        "the revive read its file from disk instead of the bytes it was admitted with"
    );
}

#[test]
fn images_decoded_from_one_file_share_one_copy_even_while_the_first_decodes() {
    let _isolated = isolated();
    let dir = tempfile::tempdir().unwrap();
    let assets = ImageAssets::spilling_to(ImageAssetBudget::editor(), config(&dir));
    let encoded = noise(400, 13);
    let decode = hold_decodes();
    let first = assets.decode_preview(Arc::clone(&encoded)).unwrap();
    decode.wait("the first decode");
    let second = assets.decode_preview(Arc::clone(&encoded)).unwrap();
    decode.open.send(()).unwrap();
    for handle in [&first, &second] {
        revived(&assets, handle);
    }
    let len = encoded.len() as u64;
    drop(encoded);

    assert_eq!(assets.memory().encoded_bytes, len);
    offscreen(&assets, &[&first, &second]);
    let memory = until("the file to move to disk", &assets, |memory| {
        memory.encoded_bytes == 0
    });
    assert_eq!(memory.spilled_bytes, len);
}

#[test]
fn a_file_shared_with_an_image_on_screen_stays_in_memory() {
    let _isolated = isolated();
    let dir = tempfile::tempdir().unwrap();
    let assets = ImageAssets::spilling_to(ImageAssetBudget::editor(), config(&dir));
    let encoded = noise(400, 19);
    let visible = shown(&assets, &encoded);
    let scrolled_away = shown(&assets, &encoded);
    assets.retire(visible.id());
    assets.retire(scrolled_away.id());

    assets.spill_offscreen(&HashSet::from([visible.id()]));
    let memory = assets.memory();
    assert_eq!(memory.spilled_bytes, 0);
    assert_eq!(memory.encoded_bytes, encoded.len() as u64);
}

#[test]
fn releasing_spilled_images_shrinks_the_file_on_disk() {
    let _isolated = isolated();
    let dir = tempfile::tempdir().unwrap();
    let assets = ImageAssets::spilling_to(ImageAssetBudget::editor(), config(&dir));
    let first_file = noise(400, 17);
    let first = shown(&assets, &first_file);
    offscreen(&assets, &[&first]);
    until("the first file to move to disk", &assets, |memory| {
        memory.encoded_bytes == 0
    });
    let second_file = noise(300, 53);
    let second = shown(&assets, &second_file);
    offscreen(&assets, &[&second]);
    until("the second file to move to disk", &assets, |memory| {
        memory.encoded_bytes == 0
    });
    let both = (first_file.len() + second_file.len()) as u64;
    assert_eq!(spill_file_len(&assets), both);

    drop(second);
    assets.spill_offscreen(&HashSet::new());
    let memory = until("the file to shrink to its first image", &assets, |memory| {
        memory.spill_file_bytes == first_file.len() as u64
    });
    assert_eq!(memory.spilled_bytes, first_file.len() as u64);
    assert_eq!(spill_file_len(&assets), first_file.len() as u64);

    drop(first);
    assets.spill_offscreen(&HashSet::new());
    until("the file to shrink to nothing", &assets, |memory| {
        memory.spill_file_bytes == 0
    });
    assert_eq!(spill_file_len(&assets), 0);
}

#[test]
fn a_spill_directory_that_cannot_be_opened_pauses_spilling_then_wakes_to_retry() {
    let _isolated = isolated();
    let dir = tempfile::tempdir().unwrap();
    let assets = ImageAssets::spilling_to(
        ImageAssetBudget::editor(),
        SpillConfig {
            dir: dir.path().join("missing"),
            retry_after: Duration::ZERO,
        },
    );
    let encoded = noise(400, 23);
    let handle = shown(&assets, &encoded);
    let len = encoded.len() as u64;
    drop(encoded);
    let (count, _subscription) = wakes(&assets);
    let waiting = hold_waiting();

    offscreen(&assets, &[&handle]);
    waiting.wait("the spiller pausing after the failed open");
    let memory = assets.memory();
    assert_eq!(memory.spill_failures, 1);
    assert_eq!(
        memory
            .last_spill_failure
            .map(|failure| (failure.step, failure.kind)),
        Some((SpillStep::Open, std::io::ErrorKind::NotFound))
    );
    assert_eq!(memory.encoded_bytes, len);
    assets.spill_offscreen(&HashSet::new());
    assert_eq!(
        assets.memory().spilled_bytes,
        0,
        "a paused spiller took more work"
    );

    let before = count.load(Ordering::SeqCst);
    waiting.open.send(()).unwrap();
    woken(&count, before, "when the pause ended");
    assets.spill_offscreen(&HashSet::new());
    until("the retry", &assets, |memory| memory.spill_failures == 2);
    assets.revive(handle.id(), Detail::STANDARD);
    assert!(matches!(
        revived(&assets, &handle),
        ImageStatus::Ready { .. }
    ));
}

#[test]
fn space_freed_by_the_spill_thread_wakes_the_app_for_a_file_that_did_not_fit() {
    let _isolated = isolated();
    let dir = tempfile::tempdir().unwrap();
    let first_file = noise(400, 67);
    let second_file = noise(400, 71);
    let assets = ImageAssets::spilling_to(
        ImageAssetBudget {
            spilled_bytes: first_file.len().max(second_file.len()) as u64,
            ..ImageAssetBudget::editor()
        },
        config(&dir),
    );
    let first = shown(&assets, &first_file);
    let second = shown(&assets, &second_file);
    let spill = hold_spills();
    offscreen(&assets, &[&first]);
    spill.wait("the spill thread picking up the first file");
    offscreen(&assets, &[&second]);
    drop(first);
    let (count, _subscription) = wakes(&assets);

    spill.open.send(()).unwrap();
    woken(&count, 0, "when the first file's space was freed");
    assets.spill_offscreen(&HashSet::new());
    let memory = until("the second file to move to disk", &assets, |memory| {
        memory.encoded_bytes == 0
    });
    assert_eq!(memory.spilled_bytes, second_file.len() as u64);
}

#[test]
fn a_queued_file_whose_image_comes_back_on_screen_stays_in_memory() {
    let _isolated = isolated();
    let dir = tempfile::tempdir().unwrap();
    let assets = ImageAssets::spilling_to(ImageAssetBudget::editor(), config(&dir));
    let first_file = noise(400, 73);
    let second_file = noise(400, 79);
    let first = shown(&assets, &first_file);
    let second = shown(&assets, &second_file);
    let spill = hold_spills();
    offscreen(&assets, &[&first, &second]);
    spill.wait("the spill thread picking up a file");
    let queued = {
        let state = lock(&assets.state);
        let queued = state
            .spiller
            .queue
            .front()
            .and_then(std::sync::Weak::upgrade)
            .expect("one file waits behind the one being written");
        [&first, &second]
            .into_iter()
            .find(|handle| {
                state
                    .slot(handle.id())
                    .and_then(|slot| slot.retention.as_ref())
                    .is_some_and(|retention| Arc::ptr_eq(&retention.encoded, &queued))
            })
            .expect("the queued file belongs to one of the images")
            .id()
    };

    assets.spill_offscreen(&HashSet::from([queued]));
    spill.open.send(()).unwrap();
    spiller_idle(&assets);
    let memory = assets.memory();
    let back_on_screen = if queued == first.id() {
        &first_file
    } else {
        &second_file
    };
    assert_eq!(memory.encoded_bytes, back_on_screen.len() as u64);
}

#[test]
fn a_failed_write_returns_every_queued_file_to_memory_and_counts_once() {
    let _isolated = isolated();
    let dir = tempfile::tempdir().unwrap();
    let assets = ImageAssets::spilling_to(ImageAssetBudget::editor(), config(&dir));
    let first_file = noise(400, 59);
    let second_file = noise(400, 61);
    let first = shown(&assets, &first_file);
    let second = shown(&assets, &second_file);
    lock(&assets.state)
        .spiller
        .arena
        .space()
        .holes
        .insert(u64::MAX - (1 << 30), 1 << 30);

    offscreen(&assets, &[&first, &second]);
    let memory = until("the failed write", &assets, |memory| {
        memory.spill_failures == 1 && memory.spilled_bytes == 0
    });
    assert_eq!(
        memory.last_spill_failure.map(|failure| failure.step),
        Some(SpillStep::Write)
    );
    assert_eq!(
        memory.encoded_bytes,
        (first_file.len() + second_file.len()) as u64
    );
    assert_eq!(assets.memory().spill_failures, 1);
}

#[test]
fn a_cancelled_load_wakes_the_app_for_a_revive_it_crowded_out() {
    let _isolated = isolated();
    let dir = tempfile::tempdir().unwrap();
    let spilled_file = noise(400, 37);
    let busy_file = noise(400, 41);
    let assets = ImageAssets::spilling_to(
        ImageAssetBudget {
            pending_bytes: spilled_file.len().max(busy_file.len()) + 1024,
            ..ImageAssetBudget::editor()
        },
        config(&dir),
    );
    let spilled = shown(&assets, &spilled_file);
    offscreen(&assets, &[&spilled]);
    until("the file to move to disk", &assets, |memory| {
        memory.encoded_bytes == 0
    });
    let decode = hold_decodes();
    let busy = assets.decode_preview(Arc::clone(&busy_file)).unwrap();
    decode.wait("the other load");

    assets.revive(spilled.id(), Detail::STANDARD);
    assert_eq!(
        assets.memory().pending_bytes,
        busy_file.len(),
        "the revive loaded its file past the pending budget"
    );
    drop(busy);
    let (count, _subscription) = wakes(&assets);
    decode.open.send(()).unwrap();
    woken(&count, 0, "when the cancelled load returned its budget");

    assets.revive(spilled.id(), Detail::STANDARD);
    assert!(matches!(
        revived(&assets, &spilled),
        ImageStatus::Ready { .. }
    ));
}

#[test]
fn a_dropped_image_whose_file_was_loading_from_disk_wakes_the_app_for_a_file_that_did_not_fit() {
    let _isolated = isolated();
    let dir = tempfile::tempdir().unwrap();
    let loading_file = noise(400, 83);
    let waiting_file = noise(400, 89);
    let assets = ImageAssets::spilling_to(
        ImageAssetBudget {
            spilled_bytes: loading_file.len().max(waiting_file.len()) as u64,
            ..ImageAssetBudget::editor()
        },
        config(&dir),
    );
    let loading = shown(&assets, &loading_file);
    let waiting = shown(&assets, &waiting_file);
    offscreen(&assets, &[&loading]);
    until("the first file to move to disk", &assets, |memory| {
        memory.spilled_bytes == loading_file.len() as u64
    });
    let decode = hold_decodes();
    assets.revive(loading.id(), Detail::STANDARD);
    decode.wait("the revive loading its file from disk");
    drop(loading);
    offscreen(&assets, &[&waiting]);
    spiller_idle(&assets);
    assert_eq!(
        assets.memory().encoded_bytes,
        waiting_file.len() as u64,
        "the second file moved to disk while the first still filled the budget"
    );
    let (count, _subscription) = wakes(&assets);

    decode.open.send(()).unwrap();
    woken(&count, 0, "when the cancelled load freed the first file's space");
    assets.spill_offscreen(&HashSet::new());
    let memory = until("the second file to move to disk", &assets, |memory| {
        memory.encoded_bytes == 0
    });
    assert_eq!(memory.spilled_bytes, waiting_file.len() as u64);
}

#[test]
fn a_file_too_large_for_the_space_left_does_not_hold_back_smaller_ones() {
    let _isolated = isolated();
    let dir = tempfile::tempdir().unwrap();
    let large_file = noise(600, 29);
    let small_file = noise(300, 31);
    let assets = ImageAssets::spilling_to(
        ImageAssetBudget {
            spilled_bytes: small_file.len() as u64 + 1024,
            ..ImageAssetBudget::editor()
        },
        config(&dir),
    );
    let large = shown(&assets, &large_file);
    let small = shown(&assets, &small_file);

    offscreen(&assets, &[&large, &small]);
    let memory = until("the small file to move to disk", &assets, |memory| {
        memory.encoded_bytes == large_file.len() as u64
    });
    assert_eq!(memory.spilled_bytes, small_file.len() as u64);
}

#[test]
fn freed_space_is_reused_best_fit_and_appending_never_grows_past_the_budget() {
    let dir = tempfile::tempdir().unwrap();
    let arena = Arena::new(dir.path().to_owned(), 100);
    let first = arena.reserve(30).unwrap();
    let second = arena.reserve(10).unwrap();
    let third = arena.reserve(10).unwrap();
    let fourth = arena.reserve(20).unwrap();
    assert_eq!(
        (first.offset, second.offset, third.offset, fourth.offset),
        (0, 30, 40, 50)
    );

    drop(first);
    drop(third);
    let snug = arena.reserve(10).unwrap();
    assert_eq!(snug.offset, 40, "a small file took the larger hole");
    assert!(
        arena.reserve(40).is_none(),
        "a file that fits no hole grew the arena past its budget"
    );
    assert_eq!(arena.usage().denied, 1);
    let reused = arena.reserve(30).unwrap();
    assert_eq!(reused.offset, 0);

    drop(fourth);
    assert_eq!(arena.space().end, 50);
    drop(snug);
    drop(second);
    drop(reused);
    let space = arena.space();
    assert_eq!((space.end, space.used), (0, 0));
    assert!(space.holes.is_empty());
}
