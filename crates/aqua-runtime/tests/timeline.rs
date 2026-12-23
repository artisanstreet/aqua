use std::time::Duration;

use aqua_motion::Easing;
use aqua_runtime::{Diagnostic, Runtime};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::ui::Container;
use aqua_ui::program::NodeProperty;
use aqua_ui::style::timeline::{Key, Timeline};
use aqua_ui::style::{px, Style};
use aqua_ui::UiDiagnostic;

fn fade() -> Timeline {
    Timeline::new(Duration::from_secs(1)).opacity([
        Key::new(0.0, 0.0, Easing::Linear),
        Key::new(1.0, 1.0, Easing::Linear),
    ])
}

fn mounted(timeline: Timeline) -> Runtime {
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime.set_viewport(200.0, 100.0, 1.0);
    runtime.advance_clock(10.0);
    runtime
        .mount(move |_| {
            Container::new()
                .child(
                    Container::new()
                        .style(
                            Style::new()
                                .width(px(50.0))
                                .height(px(20.0))
                                .timeline(timeline),
                        )
                        .build()
                        .with_key("faded"),
                )
                .build()
        })
        .unwrap();
    runtime
}

fn opacity(runtime: &Runtime) -> Option<f32> {
    let key = aqua_ui::tree::hash_key(aqua_ui::element::Key::from("faded"));
    let node = runtime.tree().sole_node_with_key(key).unwrap();
    runtime.tree().paint(node).unwrap().opacity
}

#[test]
fn a_timeline_plays_from_mount_without_the_app_rebuilding() {
    let mut runtime = mounted(fade());
    assert_eq!(runtime.build_frame().unwrap(), Some(10.0));
    assert_eq!(opacity(&runtime), Some(0.0));
    runtime.advance_clock(10.5);
    assert_eq!(runtime.build_frame().unwrap(), Some(10.5));
    assert_eq!(opacity(&runtime), Some(0.5));
    runtime.advance_clock(11.0);
    assert_eq!(runtime.build_frame().unwrap(), None);
    assert_eq!(opacity(&runtime), None);
}

#[test]
fn a_node_mounted_mid_run_picks_up_where_it_left_off() {
    let mut runtime = mounted(fade().elapsed(Duration::from_millis(250)));
    runtime.build_frame().unwrap();
    assert_eq!(opacity(&runtime), Some(0.25));
}

#[test]
fn rebuilding_with_the_same_timeline_keeps_the_run_going() {
    let mut runtime = mounted(fade());
    runtime.build_frame().unwrap();
    runtime.advance_clock(10.5);
    runtime
        .refresh_subtree(
            "faded",
            Container::new()
                .style(
                    Style::new()
                        .width(px(50.0))
                        .height(px(20.0))
                        .timeline(fade()),
                )
                .build()
                .with_key("faded"),
        )
        .unwrap();
    runtime.build_frame().unwrap();
    assert_eq!(opacity(&runtime), Some(0.5));
}

#[test]
fn rebuilding_every_frame_only_to_change_paint_is_reported() {
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime.set_viewport(200.0, 100.0, 1.0);
    let element = |opacity: f32| {
        Container::new()
            .style(
                Style::new()
                    .width(px(50.0))
                    .height(px(20.0))
                    .opacity(opacity),
            )
            .build()
            .with_key("pulsing")
    };
    runtime
        .mount(move |_| Container::new().child(element(0.0)).build())
        .unwrap();
    runtime.build_frame().unwrap();
    let mut reported = Vec::new();
    let mut rebuild_line = 0;
    for frame in 1..=40 {
        runtime.advance_clock(f64::from(frame) / 60.0);
        rebuild_line = line!() + 1;
        let refreshed = runtime.refresh_subtree("pulsing", element(frame as f32 / 40.0));
        assert!(refreshed.unwrap());
        runtime.build_frame().unwrap();
        reported.extend(runtime.take_diagnostics());
    }
    let [Diagnostic::Ui(UiDiagnostic::AnimatedByRebuild { property, at, .. })] = &reported[..]
    else {
        panic!("expected one animated rebuild, got {reported:?}");
    };
    assert_eq!(*property, NodeProperty::Paint);
    assert_eq!((at.file(), at.line()), (file!(), rebuild_line));
}

#[test]
fn reduced_motion_shows_the_resting_paint_at_once() {
    let mut runtime = mounted(fade());
    runtime
        .host_mut()
        .set_reduced_motion(aqua_ui::motion::ReducedMotion::Reduce, 10.0);
    assert_eq!(runtime.build_frame().unwrap(), None);
    assert_eq!(opacity(&runtime), None);
}
