use std::time::Duration;

use aqua_protocol::Instant;

use aqua_transport::{TrimAction, TrimInput, TrimPolicy, IDLE_TRIM_AFTER, VISIBLE_IDLE_TRIM_AFTER};

fn quiet() -> TrimInput {
    TrimInput {
        now: Instant::from_nanos(0),
        uploaded: false,
        cpu_time: Duration::from_millis(1),
        gpu_time: Some(Duration::from_millis(1)),
        budget: Duration::from_micros(16_667),
    }
}

fn run(policy: &mut TrimPolicy, frames: u32, input: TrimInput) -> Vec<TrimAction> {
    (0..frames).map(|_| policy.presented(input)).collect()
}

#[test]
fn trims_unused_entries_once_per_interval_of_quiet_frames() {
    let mut policy = TrimPolicy::new();
    let actions = run(&mut policy, 650, quiet());
    let trims: Vec<usize> = actions
        .iter()
        .enumerate()
        .filter(|(_, action)| matches!(action, TrimAction::Unused(_)))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(trims, vec![299, 599]);
}

#[test]
fn never_trims_a_frame_that_uploaded_or_that_used_most_of_its_budget() {
    let mut policy = TrimPolicy::new();
    let uploading = TrimInput {
        uploaded: true,
        ..quiet()
    };
    assert!(run(&mut policy, 400, uploading)
        .iter()
        .all(|action| *action == TrimAction::Keep));
    let slow_gpu = TrimInput {
        gpu_time: Some(Duration::from_millis(12)),
        ..quiet()
    };
    assert!(run(&mut policy, 400, slow_gpu)
        .iter()
        .all(|action| *action == TrimAction::Keep));
    let slow_cpu = TrimInput {
        cpu_time: Duration::from_millis(12),
        gpu_time: None,
        ..quiet()
    };
    assert!(run(&mut policy, 400, slow_cpu)
        .iter()
        .all(|action| *action == TrimAction::Keep));
}

#[test]
fn a_deferred_trim_happens_on_the_first_quiet_frame_afterwards() {
    let mut policy = TrimPolicy::new();
    let uploading = TrimInput {
        uploaded: true,
        ..quiet()
    };
    run(&mut policy, 500, uploading);
    assert!(matches!(policy.presented(quiet()), TrimAction::Unused(_)));
}

#[test]
fn a_full_trim_restarts_the_interval_of_quiet_frames() {
    let mut policy = TrimPolicy::new();
    run(&mut policy, 250, quiet());
    policy.trimmed();
    let actions = run(&mut policy, 300, quiet());
    assert!(actions[..299]
        .iter()
        .all(|action| *action == TrimAction::Keep));
    assert!(matches!(actions[299], TrimAction::Unused(_)));
}

fn at(seconds: f64) -> Instant {
    Instant::from_nanos((seconds * 1e9) as u64)
}

#[test]
fn the_idle_deadline_follows_the_last_frame_until_a_trim_ends_it() {
    let mut policy = TrimPolicy::new();
    assert_eq!(policy.idle_deadline(IDLE_TRIM_AFTER), None);
    for shown in [10.0, 10.5] {
        policy.presented(TrimInput {
            now: at(shown),
            ..quiet()
        });
        assert_eq!(
            policy.idle_deadline(IDLE_TRIM_AFTER),
            Some(at(shown) + IDLE_TRIM_AFTER)
        );
        assert_eq!(
            policy.idle_deadline(VISIBLE_IDLE_TRIM_AFTER),
            Some(at(shown) + VISIBLE_IDLE_TRIM_AFTER)
        );
    }
    policy.trimmed();
    assert_eq!(policy.idle_deadline(IDLE_TRIM_AFTER), None);
    assert_eq!(policy.idle_deadline(VISIBLE_IDLE_TRIM_AFTER), None);
    policy.presented(TrimInput {
        now: at(20.0),
        ..quiet()
    });
    assert_eq!(
        policy.idle_deadline(IDLE_TRIM_AFTER),
        Some(at(20.0) + IDLE_TRIM_AFTER)
    );
}
