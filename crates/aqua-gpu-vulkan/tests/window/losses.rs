use std::time::{Duration, Instant};

use aqua_gpu_vulkan::window::losses::{Losses, Verdict, LOSS_SPAN};

#[test]
fn an_adapter_is_excluded_on_its_third_loss_within_the_span_and_stays_excluded() {
    let start = Instant::now();
    let at = |seconds: u64| start + Duration::from_secs(seconds);
    let mut losses = Losses::default();
    assert_eq!(losses.record("Radeon", at(0)), Verdict::Retry);
    assert_eq!(losses.record("llvmpipe", at(1)), Verdict::Retry);
    assert_eq!(losses.record("Radeon", at(2)), Verdict::Retry);
    assert!(losses.excluded().is_empty());
    assert_eq!(losses.record("Radeon", at(3)), Verdict::Exclude);
    assert_eq!(losses.excluded(), ["Radeon"]);
    assert_eq!(losses.record("Radeon", at(4)), Verdict::Retry);
    assert_eq!(
        losses.record("Radeon", at(3) + LOSS_SPAN * 10),
        Verdict::Retry
    );
    assert_eq!(losses.excluded(), ["Radeon"]);
}

#[test]
fn losses_spread_wider_than_the_span_never_exclude_an_adapter() {
    let start = Instant::now();
    let mut losses = Losses::default();
    for step in 0..10 {
        let at = start + (LOSS_SPAN / 2 + Duration::from_secs(1)) * step;
        assert_eq!(losses.record("Radeon", at), Verdict::Retry, "loss {step}");
    }
    assert!(losses.excluded().is_empty());
}
