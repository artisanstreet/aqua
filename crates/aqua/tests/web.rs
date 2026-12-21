#[path = "../src/web/pacing.rs"]
#[allow(dead_code)]
mod pacing;
#[path = "../src/web/viewport.rs"]
mod viewport;

use std::time::Duration;

use aqua_graph::Extent;
use aqua_protocol::LogicalSize;
use pacing::{plan, Demand, Gpu, Plan, Refresh, Visibility};
use viewport::{client_scale, Measurement, Viewport};

const REFRESH_165: Duration = Duration::from_micros(6_061);

fn measured(css: LogicalSize, ratio: f64) -> Measurement {
    Measurement {
        css,
        ratio,
        pinch: 1.0,
        device: None,
        max_extent: 8192,
    }
}

fn host_extent(viewport: Viewport) -> Extent {
    let scale = viewport.scale as f32;
    Extent::new(
        (viewport.logical.width as f32 * scale).round() as u32,
        (viewport.logical.height as f32 * scale).round() as u32,
    )
}

#[test]
fn a_screen_reader_targets_the_same_button_on_retina_and_software_canvases() {
    let portrait = LogicalSize::new(390.0, 844.0);
    let landscape = LogicalSize::new(816.0, 280.0);
    for (size, ratio, x, y) in [
        (portrait, 2.0, 298.5, 396.0),
        (portrait, 3.0, 298.5, 396.0),
        (landscape, 1.3125, 625.0, 235.0),
    ] {
        let viewport = Viewport::fit(measured(size, ratio));
        let (sx, sy) = client_scale(size, viewport.physical);
        let physical_x = (x * viewport.scale).round();
        let physical_y = (y * viewport.scale).round();
        assert!((physical_x * sx - x).abs() < 1.0);
        assert!((physical_y * sy - y).abs() < 1.0);
    }
}

#[test]
fn a_fractional_canvas_uses_the_exact_device_pixel_box_the_browser_reports() {
    let css = LogicalSize::new(1906.4000244140625, 930.4000244140625);
    let viewport = Viewport::fit(Measurement {
        device: Some(Extent::new(2383, 1163)),
        ..measured(css, 1.25)
    });
    assert_eq!(viewport.physical, Extent::new(2383, 1163));
    assert_eq!(viewport.scale, 1.25);
    assert!((viewport.logical.width - css.width).abs() < 0.01);
    assert_eq!(host_extent(viewport), viewport.physical);
}

#[test]
fn a_fractional_canvas_without_a_device_box_keeps_the_host_extent_in_step() {
    let viewport = Viewport::fit(measured(LogicalSize::new(1001.3, 517.7), 1.5));
    assert_eq!(viewport.physical, Extent::new(1502, 777));
    assert_eq!(host_extent(viewport), viewport.physical);
}

#[test]
fn browser_zoom_that_keeps_the_device_box_changes_the_logical_size() {
    let device = Some(Extent::new(2000, 1000));
    let before = Viewport::fit(Measurement {
        device,
        ..measured(LogicalSize::new(1600.0, 800.0), 1.25)
    });
    let zoomed = Viewport::fit(Measurement {
        device,
        ..measured(LogicalSize::new(1333.3333740234375, 666.6666870117188), 1.5)
    });
    assert_eq!(before.physical, zoomed.physical);
    assert_eq!(zoomed.scale, 1.5);
    assert!((zoomed.logical.width - 1333.33).abs() < 0.01);
}

#[test]
fn a_stale_device_box_from_before_a_zoom_change_is_ignored() {
    let viewport = Viewport::fit(Measurement {
        device: Some(Extent::new(2000, 1000)),
        ..measured(LogicalSize::new(800.0, 400.0), 2.0)
    });
    assert_eq!(viewport.physical, Extent::new(1600, 800));
}

#[test]
fn a_three_x_display_renders_at_its_full_density() {
    let viewport = Viewport::fit(measured(LogicalSize::new(390.0, 844.0), 3.0));
    assert_eq!(viewport.scale, 3.0);
    assert_eq!(viewport.physical, Extent::new(1170, 2532));
}

#[test]
fn pinch_zoom_raises_density_so_magnified_text_stays_sharp() {
    let viewport = Viewport::fit(Measurement {
        pinch: 1.5,
        device: Some(Extent::new(780, 1688)),
        ..measured(LogicalSize::new(390.0, 844.0), 2.0)
    });
    assert_eq!(viewport.scale, 3.0);
    assert_eq!(viewport.physical, Extent::new(1170, 2532));
    assert_eq!(viewport.logical, LogicalSize::new(390.0, 844.0));
}

#[test]
fn density_shrinks_to_keep_a_huge_canvas_within_the_texture_limit() {
    let viewport = Viewport::fit(Measurement {
        pinch: 4.0,
        ..measured(LogicalSize::new(3000.0, 1500.0), 2.0)
    });
    assert!(viewport.physical.width <= 8192);
    assert!(viewport.physical.height <= 8192);
    assert_eq!(host_extent(viewport), viewport.physical);
}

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
