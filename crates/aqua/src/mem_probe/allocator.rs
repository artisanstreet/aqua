use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering};

const HEADER: usize = 16;
const SLOTS: usize = 32768;
const DEPTH: usize = 28;

struct Slot {
    key: AtomicU32,
    live: AtomicI64,
    allocations: AtomicU64,
    blocks: AtomicI64,
    frames: [AtomicUsize; DEPTH],
}

static TABLE: [Slot; SLOTS] = [const {
    Slot {
        key: AtomicU32::new(0),
        live: AtomicI64::new(0),
        allocations: AtomicU64::new(0),
        blocks: AtomicI64::new(0),
        frames: [const { AtomicUsize::new(0) }; DEPTH],
    }
}; SLOTS];

static PROBE_LIVE: AtomicI64 = AtomicI64::new(0);

thread_local! {
    static IN_PROBE: Cell<bool> = const { Cell::new(false) };
}

#[cfg(windows)]
fn capture() -> ([usize; DEPTH], u32) {
    use windows::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    let mut frames = [std::ptr::null_mut::<std::ffi::c_void>(); DEPTH];
    let mut hash = 0u32;
    unsafe { RtlCaptureStackBackTrace(1, &mut frames, Some(&mut hash)) };
    (frames.map(|frame| frame as usize), hash.max(1))
}

#[cfg(not(windows))]
fn capture() -> ([usize; DEPTH], u32) {
    ([0; DEPTH], 1)
}

#[cfg(windows)]
fn module_base() -> usize {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    unsafe { GetModuleHandleW(None) }.map_or(0, |module| module.0 as usize)
}

#[cfg(not(windows))]
fn module_base() -> usize {
    0
}

fn slot_for(key: u32) -> Option<(&'static Slot, bool)> {
    (0..SLOTS).find_map(|probe| {
        let slot = &TABLE[(key as usize).wrapping_add(probe) % SLOTS];
        match slot
            .key
            .compare_exchange(0, key, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => Some((slot, true)),
            Err(existing) if existing == key => Some((slot, false)),
            Err(_) => None,
        }
    })
}

fn site_key() -> u32 {
    let nested = IN_PROBE.with(|flag| flag.replace(true));
    if nested {
        return 0;
    }
    let (frames, key) = capture();
    if let Some((slot, fresh)) = slot_for(key)
        && fresh
    {
        frames
            .iter()
            .zip(slot.frames.iter())
            .for_each(|(frame, cell)| cell.store(*frame, Ordering::Relaxed));
    }
    IN_PROBE.with(|flag| flag.set(false));
    key
}

fn account(key: u32, size: usize, sign: i64) {
    if key == 0 {
        PROBE_LIVE.fetch_add(sign * size as i64, Ordering::Relaxed);
        return;
    }
    if let Some((slot, _)) = slot_for(key) {
        slot.live.fetch_add(sign * size as i64, Ordering::Relaxed);
        slot.blocks.fetch_add(sign, Ordering::Relaxed);
        if sign > 0 {
            slot.allocations.fetch_add(1, Ordering::Relaxed);
        }
    }
}

pub fn site_report() -> String {
    let base = module_base();
    let mut rows = TABLE
        .iter()
        .filter(|slot| slot.live.load(Ordering::Relaxed) > 0)
        .map(|slot| {
            let frames = slot
                .frames
                .iter()
                .map(|frame| frame.load(Ordering::Relaxed))
                .filter(|frame| *frame != 0)
                .map(|frame| format!("{:x}", frame.wrapping_sub(base)))
                .collect::<Vec<_>>()
                .join(",");
            (
                slot.live.load(Ordering::Relaxed),
                slot.allocations.load(Ordering::Relaxed),
                slot.blocks.load(Ordering::Relaxed),
                frames,
            )
        })
        .collect::<Vec<_>>();
    rows.sort_by_key(|(live, _, _, _)| std::cmp::Reverse(*live));
    let header = format!(
        "aqua-heap-chains probe_live={} live_total={} live_blocks={} base={base:x}",
        PROBE_LIVE.load(Ordering::Relaxed),
        LIVE.load(Ordering::Relaxed),
        rows.iter().map(|(_, _, blocks, _)| *blocks).sum::<i64>()
    );
    std::iter::once(header)
        .chain(rows.into_iter().map(|(live, count, blocks, frames)| {
            format!("chain live={live} allocs={count} blocks={blocks} rel={frames}")
        }))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn dump_chains() {
    if let Some(path) = std::env::var_os("AQUA_HEAP_CHAINS_FILE") {
        let _ = std::fs::write(path, site_report());
    }
}

pub struct Probe;

pub static LIVE: AtomicU64 = AtomicU64::new(0);
pub static PEAK: AtomicU64 = AtomicU64::new(0);
pub static BUCKETS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

fn bucket(size: usize) -> usize {
    match size {
        0..=256 => 0,
        257..=4096 => 1,
        4097..=65536 => 2,
        65537..=1048576 => 3,
        1048577..=16777216 => 4,
        _ => 5,
    }
}

fn base_layout(layout: Layout) -> Layout {
    let align = layout.align().max(HEADER);
    unsafe { Layout::from_size_align_unchecked(layout.size() + align, align) }
}

fn offset(layout: Layout) -> usize {
    layout.align().max(HEADER)
}

unsafe fn finish_alloc(base: *mut u8, layout: Layout) -> *mut u8 {
    if base.is_null() {
        return base;
    }
    let key = site_key();
    let user = unsafe { base.add(offset(layout)) };
    unsafe {
        user.sub(HEADER).cast::<u32>().write(key);
        user.sub(HEADER)
            .cast::<u64>()
            .add(1)
            .write(layout.size() as u64);
    }
    account(key, layout.size(), 1);
    let now = LIVE.fetch_add(layout.size() as u64, Ordering::Relaxed) + layout.size() as u64;
    PEAK.fetch_max(now, Ordering::Relaxed);
    BUCKETS[bucket(layout.size())].fetch_add(layout.size() as u64, Ordering::Relaxed);
    user
}

unsafe fn release(ptr: *mut u8, layout: Layout) -> *mut u8 {
    let key = unsafe { ptr.sub(HEADER).cast::<u32>().read() };
    account(key, layout.size(), -1);
    LIVE.fetch_sub(layout.size() as u64, Ordering::Relaxed);
    BUCKETS[bucket(layout.size())].fetch_sub(layout.size() as u64, Ordering::Relaxed);
    unsafe { ptr.sub(offset(layout)) }
}

unsafe impl GlobalAlloc for Probe {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let base = unsafe { System.alloc(base_layout(layout)) };
        unsafe { finish_alloc(base, layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let base = unsafe { System.alloc_zeroed(base_layout(layout)) };
        unsafe { finish_alloc(base, layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let base = unsafe { release(ptr, layout) };
        unsafe { System.dealloc(base, base_layout(layout)) };
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_layout = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        let fresh = unsafe { self.alloc(new_layout) };
        if !fresh.is_null() {
            unsafe {
                std::ptr::copy_nonoverlapping(ptr, fresh, layout.size().min(new_size));
                self.dealloc(ptr, layout);
            }
        }
        fresh
    }
}

#[global_allocator]
static ALLOC: Probe = Probe;

pub fn summary() -> String {
    let b: Vec<u64> = BUCKETS
        .iter()
        .map(|b| b.load(Ordering::Relaxed) / 1024)
        .collect();
    format!(
        "live_kb={} peak_kb={} buckets_kb(<=256,4k,64k,1m,16m,>)={:?}",
        LIVE.load(Ordering::Relaxed) / 1024,
        PEAK.load(Ordering::Relaxed) / 1024,
        b
    )
}
