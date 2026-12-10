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
