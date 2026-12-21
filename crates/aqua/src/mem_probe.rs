#[cfg(feature = "probe-allocator")]
mod allocator;

#[cfg(feature = "probe-allocator")]
pub use allocator::{dump_chains, summary};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessHeap {
    pub allocated: u64,
    pub committed: u64,
}

fn unsupported(what: &str) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        format!("{what} is not available on this target"),
    )
}

#[cfg(windows)]
pub fn process_heap() -> std::io::Result<ProcessHeap> {
    use windows::Win32::System::Memory::{GetProcessHeap, HeapSummary, HEAP_SUMMARY};
    let heap = unsafe { GetProcessHeap() }?;
    let mut summary = HEAP_SUMMARY {
        cb: std::mem::size_of::<HEAP_SUMMARY>() as u32,
        ..HEAP_SUMMARY::default()
    };
    unsafe { HeapSummary(heap, 0, &mut summary) }.ok()?;
    Ok(ProcessHeap {
        allocated: summary.cbAllocated as u64,
        committed: summary.cbCommitted as u64,
    })
}

#[cfg(target_vendor = "apple")]
pub fn process_heap() -> std::io::Result<ProcessHeap> {
    #[repr(C)]
    #[derive(Default)]
    struct MallocStatistics {
        blocks_in_use: u32,
        size_in_use: usize,
        max_size_in_use: usize,
        size_allocated: usize,
    }
    unsafe extern "C" {
        fn malloc_zone_statistics(zone: *mut std::ffi::c_void, statistics: *mut MallocStatistics);
    }
    let mut statistics = MallocStatistics::default();
    unsafe { malloc_zone_statistics(std::ptr::null_mut(), &mut statistics) };
    Ok(ProcessHeap {
        allocated: statistics.size_in_use as u64,
        committed: statistics.size_allocated as u64,
    })
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn process_heap() -> std::io::Result<ProcessHeap> {
    #[repr(C)]
    struct Mallinfo2 {
        arena: usize,
        ordblks: usize,
        smblks: usize,
        hblks: usize,
        hblkhd: usize,
        usmblks: usize,
        fsmblks: usize,
        uordblks: usize,
        fordblks: usize,
        keepcost: usize,
    }
    unsafe extern "C" {
        fn mallinfo2() -> Mallinfo2;
    }
    let info = unsafe { mallinfo2() };
    Ok(ProcessHeap {
        allocated: (info.uordblks + info.hblkhd) as u64,
        committed: (info.arena + info.hblkhd) as u64,
    })
}

#[cfg(not(any(
    windows,
    target_vendor = "apple",
    all(target_os = "linux", target_env = "gnu")
)))]
pub fn process_heap() -> std::io::Result<ProcessHeap> {
    Err(unsupported("a heap summary"))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessMemory {
    pub private: u64,
    pub working_set: u64,
}

#[cfg(windows)]
pub fn process_memory() -> std::io::Result<ProcessMemory> {
    use windows::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..PROCESS_MEMORY_COUNTERS_EX::default()
    };
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            counters.cb,
        )
    }?;
    Ok(ProcessMemory {
        private: counters.PrivateUsage as u64,
        working_set: counters.WorkingSetSize as u64,
    })
}

#[cfg(target_os = "linux")]
pub fn process_memory() -> std::io::Result<ProcessMemory> {
    status_memory(&std::fs::read_to_string("/proc/self/status")?)
}

#[cfg(target_vendor = "apple")]
pub fn process_memory() -> std::io::Result<ProcessMemory> {
    #[repr(C, packed(4))]
    #[derive(Default)]
    struct TaskVmInfo {
        virtual_size: u64,
        region_count: i32,
        page_size: i32,
        resident_size: u64,
        resident_size_peak: u64,
        device: u64,
        device_peak: u64,
        internal: u64,
        internal_peak: u64,
        external: u64,
        external_peak: u64,
        reusable: u64,
        reusable_peak: u64,
        purgeable_volatile_pmap: u64,
        purgeable_volatile_resident: u64,
        purgeable_volatile_virtual: u64,
        compressed: u64,
        compressed_peak: u64,
        compressed_lifetime: u64,
        phys_footprint: u64,
    }
    const TASK_VM_INFO: u32 = 22;
    const KERN_SUCCESS: i32 = 0;
    unsafe extern "C" {
        static mach_task_self_: u32;
        fn task_info(task: u32, flavor: u32, info: *mut i32, count: *mut u32) -> i32;
    }
    let mut info = TaskVmInfo::default();
    let mut count = (std::mem::size_of::<TaskVmInfo>() / std::mem::size_of::<i32>()) as u32;
    let status = unsafe {
        task_info(
            mach_task_self_,
            TASK_VM_INFO,
            (&raw mut info).cast::<i32>(),
            &mut count,
        )
    };
    match status {
        KERN_SUCCESS => Ok(ProcessMemory {
            private: info.phys_footprint,
            working_set: info.resident_size,
        }),
        status => Err(std::io::Error::other(format!(
            "task_info(TASK_VM_INFO) returned kern_return_t {status}"
        ))),
    }
}

#[cfg(not(any(windows, target_os = "linux", target_vendor = "apple")))]
pub fn process_memory() -> std::io::Result<ProcessMemory> {
    Err(unsupported("process memory counters"))
}

pub fn status_memory(status: &str) -> std::io::Result<ProcessMemory> {
    let kibibytes = |field: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(field)?.strip_prefix(':'))
            .and_then(|value| value.trim().strip_suffix("kB")?.trim().parse::<u64>().ok())
            .map(|value| value * 1024)
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("/proc/self/status has no readable {field}"),
                )
            })
    };
    Ok(ProcessMemory {
        private: kibibytes("RssAnon")?,
        working_set: kibibytes("VmRSS")?,
    })
}

pub fn memory_report_enabled() -> bool {
    crate::switches::var_os("AQUA_MEMORY_REPORT").is_some_and(|value| value == "1")
}

#[cfg(windows)]
pub fn compact_heap() {
    use windows::Win32::System::Memory::{
        GetProcessHeap, HeapCompact, HeapOptimizeResources, HeapSetInformation, HEAP_FLAGS,
    };
    #[repr(C)]
    struct HeapOptimizeResourcesInformation {
        version: u32,
        flags: u32,
    }
    let before = process_heap();
    let started = web_time::Instant::now();
    if let Ok(heap) = unsafe { GetProcessHeap() } {
        unsafe { HeapCompact(heap, HEAP_FLAGS(0)) };
        let optimize = HeapOptimizeResourcesInformation {
            version: 1,
            flags: 0,
        };
        let result = unsafe {
            HeapSetInformation(
                Some(heap),
                HeapOptimizeResources,
                Some(&optimize as *const _ as *const std::ffi::c_void),
                std::mem::size_of::<HeapOptimizeResourcesInformation>(),
            )
        };
        if memory_report_enabled() {
            eprintln!("aqua-trim: HeapOptimizeResources {result:?}");
        }
    }
    if memory_report_enabled() {
        eprintln!(
            "aqua-trim: heap compact {:.2} ms before={before:?} after={:?}",
            started.elapsed().as_secs_f64() * 1e3,
            process_heap()
        );
    }
}

#[cfg(windows)]
pub fn return_memory_to_os() {
    compact_heap();
    trim_working_set();
}

#[cfg(windows)]
fn trim_working_set() {
    use windows::Win32::System::Memory::{
        SetProcessWorkingSetSizeEx, SETPROCESSWORKINGSETSIZEEX_FLAGS,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;
    let _ = unsafe {
        SetProcessWorkingSetSizeEx(
            GetCurrentProcess(),
            usize::MAX,
            usize::MAX,
            SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
        )
    };
}

#[cfg(target_vendor = "apple")]
pub fn compact_heap() {
    unsafe extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
    }
    let before = process_heap();
    let started = web_time::Instant::now();
    let released = unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
    if memory_report_enabled() {
        eprintln!(
            "aqua-trim: malloc_zone_pressure_relief released {released} bytes in {:.2} ms before={before:?} after={:?}",
            started.elapsed().as_secs_f64() * 1e3,
            process_heap()
        );
    }
}

#[cfg(target_vendor = "apple")]
pub fn return_memory_to_os() {
    compact_heap();
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn compact_heap() {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> std::ffi::c_int;
    }
    let before = process_heap();
    let started = web_time::Instant::now();
    let released = unsafe { malloc_trim(0) } == 1;
    if memory_report_enabled() {
        eprintln!(
            "aqua-trim: malloc_trim released={released} in {:.2} ms before={before:?} after={:?}",
            started.elapsed().as_secs_f64() * 1e3,
            process_heap()
        );
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn return_memory_to_os() {
    compact_heap();
}

#[cfg(not(any(
    windows,
    target_vendor = "apple",
    all(target_os = "linux", target_env = "gnu")
)))]
pub fn compact_heap() {
    static REPORTED: std::sync::Once = std::sync::Once::new();
    REPORTED.call_once(|| {
        eprintln!(
            "aqua: idle heap compaction is skipped: {}",
            unsupported("returning freed heap pages to the system")
        );
    });
}

#[cfg(not(any(
    windows,
    target_vendor = "apple",
    all(target_os = "linux", target_env = "gnu")
)))]
pub fn return_memory_to_os() {
    compact_heap();
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PrivateRegion {
    pub base: usize,
    pub size: usize,
    pub allocation_base: usize,
    pub protection: u32,
}

#[derive(Clone, Debug, Default)]
pub struct AddressSpaceReport {
    pub private_committed: usize,
    pub regions: Vec<PrivateRegion>,
    pub heaps: Vec<ProcessHeap>,
}

#[cfg(windows)]
pub fn address_space() -> AddressSpaceReport {
    use windows::Win32::System::Memory::{
        GetProcessHeaps, HeapSummary, VirtualQuery, HEAP_SUMMARY, MEMORY_BASIC_INFORMATION,
        MEM_COMMIT, MEM_PRIVATE,
    };
    let mut regions = Vec::new();
    let mut cursor = 0usize;
    loop {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        let written = unsafe {
            VirtualQuery(
                Some(cursor as *const std::ffi::c_void),
                &mut info,
                std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if written == 0 {
            break;
        }
        if info.State == MEM_COMMIT && info.Type == MEM_PRIVATE {
            regions.push(PrivateRegion {
                base: info.BaseAddress as usize,
                size: info.RegionSize,
                allocation_base: info.AllocationBase as usize,
                protection: info.Protect.0,
            });
        }
        match (info.BaseAddress as usize).checked_add(info.RegionSize) {
            Some(next) if next > cursor => cursor = next,
            _ => break,
        }
    }
    let mut handles = vec![windows::Win32::Foundation::HANDLE::default(); 256];
    let count = unsafe { GetProcessHeaps(&mut handles) } as usize;
    let heaps = handles
        .iter()
        .take(count.min(256))
        .filter_map(|heap| {
            let mut summary = HEAP_SUMMARY {
                cb: std::mem::size_of::<HEAP_SUMMARY>() as u32,
                ..HEAP_SUMMARY::default()
            };
            unsafe { HeapSummary(*heap, 0, &mut summary) }
                .as_bool()
                .then_some(ProcessHeap {
                    allocated: summary.cbAllocated as u64,
                    committed: summary.cbCommitted as u64,
                })
        })
        .collect();
    AddressSpaceReport {
        private_committed: regions.iter().map(|region| region.size).sum(),
        regions,
        heaps,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeapWalkClass {
    pub blocks: u64,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeapWalkReport {
    pub busy: HeapWalkClass,
    pub free_by_size: [HeapWalkClass; 6],
    pub uncommitted: HeapWalkClass,
    pub regions: u64,
}

pub const FREE_BUCKET_LIMITS: [u64; 5] = [64, 512, 4096, 65536, 1048576];

pub fn free_bucket(size: u64) -> usize {
    FREE_BUCKET_LIMITS
        .iter()
        .position(|limit| size <= *limit)
        .unwrap_or(FREE_BUCKET_LIMITS.len())
}

#[cfg(windows)]
pub fn heap_walk() -> Option<HeapWalkReport> {
    use windows::Win32::System::Memory::{
        GetProcessHeap, HeapLock, HeapUnlock, HeapWalk, PROCESS_HEAP_ENTRY,
    };
    const REGION: u16 = 0x1;
    const UNCOMMITTED: u16 = 0x2;
    const BUSY: u16 = 0x4;
    let heap = unsafe { GetProcessHeap() }.ok()?;
    if unsafe { HeapLock(heap) }.is_err() {
        return None;
    }
    let mut report = HeapWalkReport::default();
    let mut entry = PROCESS_HEAP_ENTRY::default();
    while unsafe { HeapWalk(heap, &mut entry) }.is_ok() {
        let size = u64::from(entry.cbData);
        match entry.wFlags {
            flags if flags & REGION != 0 => report.regions += 1,
            flags if flags & UNCOMMITTED != 0 => {
                report.uncommitted.blocks += 1;
                report.uncommitted.bytes += size;
            }
            flags if flags & BUSY != 0 => {
                report.busy.blocks += 1;
                report.busy.bytes += size;
            }
            _ => {
                let class = &mut report.free_by_size[free_bucket(size)];
                class.blocks += 1;
                class.bytes += size;
            }
        }
    }
    unsafe { HeapUnlock(heap) }.ok();
    Some(report)
}

#[cfg(not(windows))]
pub fn heap_walk() -> Option<HeapWalkReport> {
    None
}

pub fn heap_walk_summary() -> String {
    let Some(report) = heap_walk() else {
        return format!(
            "aqua-heapwalk: {}",
            unsupported("walking heap blocks (HeapWalk)")
        );
    };
    let free = report
        .free_by_size
        .iter()
        .zip(["<=64", "<=512", "<=4K", "<=64K", "<=1M", ">1M"])
        .map(|(class, label)| {
            format!(
                "{label}:{}x/{:.2}MiB",
                class.blocks,
                class.bytes as f64 / 1048576.0
            )
        })
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "aqua-heapwalk: regions={} busy={}x/{:.2}MiB uncommitted={}x/{:.2}MiB free {free}",
        report.regions,
        report.busy.blocks,
        report.busy.bytes as f64 / 1048576.0,
        report.uncommitted.blocks,
        report.uncommitted.bytes as f64 / 1048576.0,
    )
}

#[cfg(not(windows))]
pub fn address_space_summary() -> String {
    format!(
        "aqua-address-space: {}; {}",
        unsupported("a private region walk (VirtualQuery)"),
        stage_summary()
    )
}

#[cfg(windows)]
pub fn address_space_summary() -> String {
    let report = address_space();
    let mut by_allocation: std::collections::HashMap<usize, (usize, usize, u32)> =
        std::collections::HashMap::new();
    report.regions.iter().for_each(|region| {
        let entry =
            by_allocation
                .entry(region.allocation_base)
                .or_insert((0, 0, region.protection));
        entry.0 += region.size;
        entry.1 += 1;
    });
    let mut groups = by_allocation.into_iter().collect::<Vec<_>>();
    groups.sort_by_key(|(_, (size, _, _))| std::cmp::Reverse(*size));
    let small = groups
        .iter()
        .filter(|(_, (size, _, _))| *size < 1 << 20)
        .fold((0usize, 0usize), |(bytes, count), (_, (size, _, _))| {
            (bytes + size, count + 1)
        });
    let heap_total = report
        .heaps
        .iter()
        .fold(ProcessHeap::default(), |sum, heap| ProcessHeap {
            allocated: sum.allocated + heap.allocated,
            committed: sum.committed + heap.committed,
        });
    let per_heap = report
        .heaps
        .iter()
        .enumerate()
        .filter(|(_, heap)| heap.committed >= 256 * 1024)
        .map(|(index, heap)| {
            format!(
                "#{index} {:.1}/{:.1}",
                heap.allocated as f64 / 1048576.0,
                heap.committed as f64 / 1048576.0
            )
        })
        .collect::<Vec<_>>()
        .join(" ");
    let mut lines = vec![format!("aqua-heaps (allocated/committed MiB): {per_heap}")];
    lines.push(format!(
        "aqua-address-space: private_committed={:.1} MiB regions={} allocations={} heaps={} heap_allocated={:.1} MiB heap_committed={:.1} MiB under_1mib_allocations={} ({:.1} MiB)",
        report.private_committed as f64 / 1048576.0,
        report.regions.len(),
        groups.len(),
        report.heaps.len(),
        heap_total.allocated as f64 / 1048576.0,
        heap_total.committed as f64 / 1048576.0,
        small.1,
        small.0 as f64 / 1048576.0,
    ));
    lines.extend(
        groups
            .iter()
            .take(24)
            .map(|(base, (size, count, protect))| {
                format!(
                    "  allocation {base:#x} {:.2} MiB in {count} regions protect={protect:#x}",
                    *size as f64 / 1048576.0
                )
            }),
    );
    lines.join("\n")
}

#[cfg(not(windows))]
pub fn stage_summary() -> String {
    let mib = |bytes: u64| bytes as f64 / 1048576.0;
    let memory = match process_memory() {
        Ok(memory) => format!(
            "private_mib={:.1} resident_mib={:.1}",
            mib(memory.private),
            mib(memory.working_set)
        ),
        Err(error) => format!("process memory unreadable: {error}"),
    };
    let heap = match process_heap() {
        Ok(heap) => format!(
            "heap_allocated_mib={:.1} heap_committed_mib={:.1}",
            mib(heap.allocated),
            mib(heap.committed)
        ),
        Err(error) => format!("heap unreadable: {error}"),
    };
    format!("{memory} {heap}")
}

#[cfg(windows)]
pub fn stage_summary() -> String {
    const WRITE_COMBINE: u32 = 0x400;
    let report = address_space();
    let combined = report
        .regions
        .iter()
        .filter(|region| region.protection & WRITE_COMBINE != 0)
        .map(|region| region.size)
        .sum::<usize>();
    let committed = report.heaps.iter().map(|heap| heap.committed).sum::<u64>();
    let per_heap = report
        .heaps
        .iter()
        .enumerate()
        .filter(|(_, heap)| heap.committed >= 512 * 1024)
        .map(|(index, heap)| {
            format!(
                "#{index}={:.1}/{:.1}",
                heap.allocated as f64 / 1048576.0,
                heap.committed as f64 / 1048576.0
            )
        })
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "private_mib={:.1} write_combined_mib={:.1} heap_committed_mib={:.1} other_mib={:.1} heaps(alloc/commit)=[{per_heap}]",
        report.private_committed as f64 / 1048576.0,
        combined as f64 / 1048576.0,
        committed as f64 / 1048576.0,
        (report.private_committed as f64 - combined as f64 - committed as f64) / 1048576.0,
    )
}
