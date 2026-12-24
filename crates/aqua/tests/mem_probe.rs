use aqua::mem_probe::{status_memory, ProcessMemory};

#[test]
fn process_memory_reads_resident_and_anonymous_sizes_from_proc_status() {
    let status = "Name:\taqua\nVmPeak:\t  900000 kB\nVmRSS:\t  204800 kB\nRssAnon:\t  153600 kB\nRssFile:\t   51200 kB\n";
    assert_eq!(
        status_memory(status).expect("a full status parses"),
        ProcessMemory {
            private: 150 * 1024 * 1024,
            working_set: 200 * 1024 * 1024,
        }
    );
}

#[test]
fn process_memory_names_the_field_a_status_lacks() {
    let error =
        status_memory("Name:\taqua\nVmRSS:\t  204800 kB\n").expect_err("RssAnon is missing");
    assert!(error.to_string().contains("RssAnon"), "{error}");
}

#[test]
fn process_memory_does_not_take_a_longer_field_for_a_shorter_one() {
    let error = status_memory("VmRSSmax:\t 1 kB\nRssAnon:\t 1 kB\n").expect_err("VmRSS is missing");
    assert!(error.to_string().contains("VmRSS"), "{error}");
}

#[cfg(any(target_vendor = "apple", target_os = "linux"))]
#[test]
fn process_counters_see_a_freshly_touched_allocation() {
    const SIZE: usize = 96 * 1024 * 1024;
    let before = aqua::mem_probe::process_memory().expect("process memory is readable");
    #[cfg(any(target_vendor = "apple", target_env = "gnu"))]
    let heap_before = aqua::mem_probe::process_heap().expect("the heap summary is readable");
    let mut block = vec![0u8; SIZE];
    block.iter_mut().step_by(4096).for_each(|byte| *byte = 1);
    let after = aqua::mem_probe::process_memory().expect("process memory is readable");
    let grown = |from: u64, to: u64| to.saturating_sub(from);
    assert!(
        grown(before.working_set, after.working_set) >= SIZE as u64 / 2,
        "resident memory grew from {before:?} to {after:?}"
    );
    assert!(
        grown(before.private, after.private) >= SIZE as u64 / 2,
        "private memory grew from {before:?} to {after:?}"
    );
    #[cfg(any(target_vendor = "apple", target_env = "gnu"))]
    {
        let heap_after = aqua::mem_probe::process_heap().expect("the heap summary is readable");
        assert!(
            heap_after.allocated >= SIZE as u64,
            "a live {SIZE} byte allocation is missing from {heap_after:?}"
        );
        assert!(
            grown(heap_before.allocated, heap_after.allocated) >= SIZE as u64 / 2,
            "the heap grew from {heap_before:?} to {heap_after:?}"
        );
        assert!(heap_after.committed >= heap_after.allocated);
    }
    std::hint::black_box(&block);
}
