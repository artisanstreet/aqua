#[path = "../../src/web/pacing.rs"]
#[allow(dead_code)]
mod pacing;

use std::time::Duration;

use pacing::{plan, Demand, Gpu, Plan, Refresh, Visibility};

const REFRESH_165: Duration = Duration::from_micros(6_061);

fn demand() -> Demand {
    Demand {
        frame_in: None,
        inbox: false,
        service_in: None,
        visibility: Visibility::Shown,
        gpu: Gpu::Ready,
        refresh: REFRESH_165,
    }
}

#[test]
fn nothing_scheduled_leaves_the_page_without_animation_frames() {
    assert_eq!(plan(demand()), Plan::Idle);
}

#[test]
fn a_due_frame_waits_for_the_next_display_refresh() {
    let due = Demand {
        frame_in: Some(Duration::ZERO),
        ..demand()
    };
    assert_eq!(plan(due), Plan::Frame);
    let soon = Demand {
        frame_in: Some(Duration::from_millis(4)),
        ..demand()
    };
    assert_eq!(plan(soon), Plan::Frame);
}

#[test]
fn a_distant_deadline_sleeps_on_a_timer_until_one_refresh_before_it() {
    let later = Demand {
        frame_in: Some(Duration::from_millis(500)),
        ..demand()
    };
    assert_eq!(
        plan(later),
        Plan::Timer(Duration::from_millis(500) - REFRESH_165)
    );
}

#[test]
fn a_frame_does_not_start_while_the_previous_submission_is_on_the_gpu() {
    let busy = Demand {
        frame_in: Some(Duration::ZERO),
        gpu: Gpu::Busy,
        ..demand()
    };
    assert_eq!(plan(busy), Plan::AwaitGpu);
    assert_eq!(
        plan(Demand {
            inbox: true,
            ..busy
        }),
        Plan::Task
    );
}

#[test]
fn a_hidden_page_keeps_delivering_messages_without_drawing() {
    let hidden = Demand {
        frame_in: Some(Duration::ZERO),
        visibility: Visibility::Hidden,
        ..demand()
    };
    assert_eq!(plan(hidden), Plan::Idle);
    assert_eq!(
        plan(Demand {
            inbox: true,
            ..hidden
        }),
        Plan::Task
    );
}

#[test]
fn the_refresh_interval_is_learned_from_frames_despite_dropped_ones() {
    let mut refresh = Refresh::default();
    assert_eq!(refresh.interval(), None);
    for gap in [6_050, 6_070, 12_120, 6_060, 250_000, 6_061, 18_200] {
        refresh.observe(Duration::from_micros(gap));
    }
    let interval = refresh.interval().expect("enough consecutive frames");
    assert!((interval.as_secs_f64() * 1e6 - 6_060.0).abs() < 15.0);
}

#[test]
fn a_hidden_page_never_reports_a_refresh_interval() {
    let mut refresh = Refresh::default();
    refresh.observe(Duration::from_millis(1_000));
    refresh.observe(Duration::from_millis(1_000));
    refresh.observe(Duration::from_millis(1_000));
    assert_eq!(refresh.interval(), None);
}

#[test]
fn deferred_accessibility_updates_do_not_wait_for_the_gpu_or_a_frame() {
    let delay = Duration::from_millis(19);
    let pending = Demand {
        service_in: Some(delay),
        ..demand()
    };
    assert_eq!(plan(pending), Plan::Timer(delay));
    let busy = Demand {
        gpu: Gpu::Busy,
        frame_in: Some(Duration::ZERO),
        ..pending
    };
    assert_eq!(plan(busy), Plan::Timer(delay));
    assert_eq!(
        plan(Demand {
            service_in: Some(Duration::ZERO),
            ..busy
        }),
        Plan::Task
    );
    assert_eq!(
        plan(Demand {
            frame_in: Some(Duration::from_secs(1)),
            ..pending
        }),
        Plan::Timer(delay)
    );
}
