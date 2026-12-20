use aqua_gpu_vulkan::window::sizing::{fit, settle, Fit, Sizing};
use aqua_graph::Extent;

fn extent(width: u32, height: u32) -> Extent {
    Extent { width, height }
}

#[test]
fn slack_reuses_a_larger_swapchain_within_the_slack_and_steps_past_it() {
    let capacity = extent(1024, 768);
    assert_eq!(fit(Sizing::Slack, capacity, extent(1000, 700)), Fit::Reuse);
    assert_eq!(fit(Sizing::Slack, capacity, extent(640, 384)), Fit::Reuse);
    assert_eq!(
        fit(Sizing::Slack, capacity, extent(639, 700)),
        Fit::Allocate(extent(640, 768))
    );
    assert_eq!(
        fit(Sizing::Slack, capacity, extent(1025, 768)),
        Fit::Allocate(extent(1152, 768))
    );
}

#[test]
fn exact_sizing_reallocates_on_every_change_and_settling_trims_the_slack() {
    let capacity = extent(1024, 768);
    assert_eq!(fit(Sizing::Exact, capacity, capacity), Fit::Reuse);
    assert_eq!(
        fit(Sizing::Exact, capacity, extent(1000, 768)),
        Fit::Allocate(extent(1000, 768))
    );
    assert_eq!(settle(capacity, capacity), Fit::Reuse);
    assert_eq!(
        settle(capacity, extent(1000, 700)),
        Fit::Allocate(extent(1000, 700))
    );
}
