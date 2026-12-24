use aqua::native::{boost_calling_thread, BOOSTED_NICE};

fn calling_thread_nice() -> i32 {
    let stat = std::fs::read_to_string("/proc/thread-self/stat").expect("procfs is mounted");
    let fields = stat
        .rsplit_once(')')
        .expect("the stat line names the command in parentheses")
        .1
        .split_whitespace()
        .collect::<Vec<_>>();
    fields[16]
        .parse()
        .expect("field 19 of stat is the nice value")
}

#[test]
fn the_boost_reports_exactly_what_the_kernel_did() {
    std::thread::spawn(|| {
        let before = calling_thread_nice();
        let outcome = boost_calling_thread();
        let after = calling_thread_nice();
        match outcome {
            Ok(()) => assert_eq!(after, BOOSTED_NICE),
            Err(refused) => {
                assert_eq!(after, before, "a refused boost leaves the thread alone");
                assert!(
                    matches!(refused.source.raw_os_error(), Some(1 | 13)),
                    "the refusal carries EPERM or EACCES: {refused}"
                );
            }
        }
    })
    .join()
    .expect("the probe thread completes");
}
