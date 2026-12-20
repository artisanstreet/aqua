use aqua::render::lower::Lowering;
use aqua_core::geometry::{CornerRadii, Insets, Rect};
use aqua_core::scene::{DisplayItem, HslTextColorMap, HslTextShimmer, QuadPulse};
use aqua_core::{HslTextColor, Oklch, Size};
use aqua_graph::PaintCommand;
use aqua_protocol::Instant;
use aqua_scene::Scene;
use aqua_text::{SharedFonts, SharedRuns};

const SIZE: Size = Size { w: 200.0, h: 100.0 };

fn pulsing_scene() -> Scene {
    let mut scene = Scene::new();
    [
        DisplayItem::PushQuadPulse(QuadPulse {
            start_ms: 123_456,
            period_ms: 1600,
            min_opacity: 0.4,
        }),
        DisplayItem::Quad {
            bounds: Rect {
                x: 10.0,
                y: 10.0,
                w: 50.0,
                h: 50.0,
            },
            corners: CornerRadii::default(),
            fill: Oklch::from_hex("#ffffff").unwrap(),
            border_widths: Insets::uniform(0.0),
            border_color: Oklch::TRANSPARENT,
            dashed: false,
        },
        DisplayItem::PopQuadPulse,
    ]
    .into_iter()
    .for_each(|item| {
        scene.insert(item);
    });
    scene
}

fn lowering() -> Lowering {
    Lowering::new(SharedFonts::new(), SharedRuns::new())
}

fn alpha_at(lowering: &mut Lowering, scene: &Scene, seconds: f64) -> f32 {
    let (commands, _, _) = lowering.commands(scene, SIZE, 1.0, Instant::from_secs_f64(seconds));
    commands
        .iter()
        .find_map(|command| match command {
            PaintCommand::Quad(quad) => Some(quad.fill.alpha),
            _ => None,
        })
        .expect("a quad")
}

#[test]
fn a_pulse_starts_at_full_opacity_whenever_the_render_thread_first_sees_it() {
    let scene = pulsing_scene();
    [0.0, 17.3, 4000.25].into_iter().for_each(|first| {
        let mut lowering = lowering();
        assert!((alpha_at(&mut lowering, &scene, first) - 1.0).abs() < 1e-6);
        assert!((alpha_at(&mut lowering, &scene, first + 0.8) - 0.4).abs() < 1e-4);
        assert!((alpha_at(&mut lowering, &scene, first + 1.6) - 1.0).abs() < 1e-4);
    });
}

#[test]
fn the_same_times_give_the_same_commands_on_any_wall_clock() {
    let scene = pulsing_scene();
    let times: Vec<f64> = (0..40).map(|step| 5.0 + f64::from(step) * 0.0061).collect();
    let run = || {
        let mut lowering = lowering();
        times
            .iter()
            .map(|seconds| {
                lowering
                    .commands(&scene, SIZE, 1.0, Instant::from_secs_f64(*seconds))
                    .0
            })
            .collect::<Vec<_>>()
    };
    let first = run();
    std::thread::sleep(std::time::Duration::from_millis(30));
    assert_eq!(first, run());
}

#[test]
fn pulsing_is_reported_while_a_pulsed_quad_exists_and_stops_when_it_goes() {
    let scene = pulsing_scene();
    let mut lowering = lowering();
    let (_, _, report) = lowering.commands(&scene, SIZE, 1.0, Instant::from_secs_f64(1.0));
    assert!(report.pulsing);
    let (_, _, report) = lowering.commands(&Scene::new(), SIZE, 1.0, Instant::from_secs_f64(1.1));
    assert!(!report.pulsing);
    assert!(!report.shimmering);
}

#[test]
fn a_pulse_that_left_the_scene_restarts_from_full_opacity_when_it_returns() {
    let scene = pulsing_scene();
    let mut lowering = lowering();
    alpha_at(&mut lowering, &scene, 0.0);
    assert!((alpha_at(&mut lowering, &scene, 0.8) - 0.4).abs() < 1e-4);
    lowering.commands(&Scene::new(), SIZE, 1.0, Instant::from_secs_f64(0.9));
    assert!((alpha_at(&mut lowering, &pulsing_scene(), 1.0) - 1.0).abs() < 1e-6);
}

fn shimmering_scene() -> Scene {
    let mut scene = Scene::new();
    [
        DisplayItem::PushHslTextShimmer(HslTextShimmer {
            map: HslTextColorMap {
                bounds: Rect {
                    x: 10.0,
                    y: 10.0,
                    w: 80.0,
                    h: 20.0,
                },
                phase: 0.0,
                spread: 30.0,
                target: HslTextColor {
                    hue_degrees: 0.0,
                    saturation: 0.0,
                    lightness: 1.0,
                    alpha: 1.0,
                },
            },
            key: 9,
            duration: std::time::Duration::from_secs(1),
            delay: std::time::Duration::from_secs(2),
        }),
        DisplayItem::PopHslTextColorMap,
    ]
    .into_iter()
    .for_each(|item| {
        scene.insert(item);
    });
    scene
}

#[test]
fn a_shimmer_keeps_its_clock_while_another_region_repaints() {
    let scene = shimmering_scene();
    let mut lowering = lowering();
    let (_, _, report) = lowering.commands(&scene, SIZE, 1.0, Instant::from_secs_f64(10.0));
    assert!(report.shimmering);
    lowering.set_cull(Some(Rect {
        x: 150.0,
        y: 60.0,
        w: 20.0,
        h: 20.0,
    }));
    let (_, _, report) = lowering.commands(&scene, SIZE, 1.0, Instant::from_secs_f64(11.0));
    assert!(report.shimmering);
    lowering.set_cull(None);
    let (_, _, report) = lowering.commands(&scene, SIZE, 1.0, Instant::from_secs_f64(11.5));
    let rest = report
        .still_micros
        .expect("the shimmer is still in its delay");
    assert!((400_000..700_000).contains(&rest), "{rest}");
}

fn quad_at(x: f32, y: f32) -> DisplayItem {
    DisplayItem::Quad {
        bounds: Rect {
            x,
            y,
            w: 20.0,
            h: 20.0,
        },
        corners: CornerRadii::default(),
        fill: Oklch::from_hex("#ffffff").unwrap(),
        border_widths: Insets::uniform(0.0),
        border_color: Oklch::TRANSPARENT,
        dashed: false,
    }
}

fn clip_far() -> DisplayItem {
    DisplayItem::PushClip {
        bounds: Rect {
            x: 150.0,
            y: 70.0,
            w: 20.0,
            h: 20.0,
        },
        radius: 0.0,
    }
}

fn scene_of(items: Vec<DisplayItem>) -> Scene {
    let mut scene = Scene::new();
    items.into_iter().for_each(|item| {
        scene.insert(item);
    });
    scene
}

fn pulse(period_ms: u32, min_opacity: f32) -> DisplayItem {
    DisplayItem::PushQuadPulse(QuadPulse {
        start_ms: 0,
        period_ms,
        min_opacity,
    })
}

fn spin(period_ms: u32) -> DisplayItem {
    DisplayItem::PushSpin(aqua_core::scene::Spin {
        center: aqua_core::Point::new(20.0, 20.0),
        period_ms,
    })
}

fn report_of(scene: &Scene) -> aqua::render::lower::LowerReport {
    let mut lowering = lowering();
    lowering.commands(scene, SIZE, 1.0, Instant::from_secs_f64(0.2));
    lowering
        .commands(scene, SIZE, 1.0, Instant::from_secs_f64(0.4))
        .2
}

#[test]
fn only_a_pulse_that_is_seen_and_changes_keeps_frames_coming() {
    let breathing = |items: Vec<DisplayItem>| report_of(&scene_of(items)).pulsing;
    assert!(breathing(vec![
        pulse(1600, 0.4),
        quad_at(10.0, 10.0),
        DisplayItem::PopQuadPulse
    ]));
    assert!(!breathing(vec![
        clip_far(),
        pulse(1600, 0.4),
        quad_at(10.0, 10.0),
        DisplayItem::PopQuadPulse,
        DisplayItem::PopClip,
    ]));
    assert!(!breathing(vec![
        pulse(1600, 0.4),
        quad_at(400.0, 10.0),
        DisplayItem::PopQuadPulse
    ]));
    assert!(!breathing(vec![
        pulse(0, 0.4),
        quad_at(10.0, 10.0),
        DisplayItem::PopQuadPulse
    ]));
    assert!(!breathing(vec![
        pulse(1600, 1.0),
        quad_at(10.0, 10.0),
        DisplayItem::PopQuadPulse
    ]));
}

#[test]
fn only_a_spinner_that_is_seen_and_turns_keeps_frames_coming() {
    let turning = |items: Vec<DisplayItem>| report_of(&scene_of(items)).spinning;
    assert!(turning(vec![
        spin(900),
        quad_at(10.0, 10.0),
        DisplayItem::PopSpin
    ]));
    assert!(!turning(vec![
        clip_far(),
        spin(900),
        quad_at(10.0, 10.0),
        DisplayItem::PopSpin,
        DisplayItem::PopClip,
    ]));
    assert!(!turning(vec![
        DisplayItem::PushTransform(aqua_core::Transform2D::translate(500.0, 0.0)),
        spin(900),
        quad_at(10.0, 10.0),
        DisplayItem::PopSpin,
        DisplayItem::PopTransform,
    ]));
    assert!(!turning(vec![
        spin(0),
        quad_at(10.0, 10.0),
        DisplayItem::PopSpin
    ]));
}

#[test]
fn a_shimmer_clipped_out_of_view_lets_the_frame_loop_rest() {
    let mut items = vec![clip_far()];
    items.extend(shimmering_scene().ordered().map(|(_, item)| item.clone()));
    items.push(DisplayItem::PopClip);
    assert!(!report_of(&scene_of(items)).shimmering);
    let mut idle = shimmering_scene();
    let shimmer = idle.ordered().next().map(|(id, _)| id).unwrap();
    let Some((_, DisplayItem::PushHslTextShimmer(sweep))) = idle.ordered().next() else {
        unreachable!()
    };
    let mut sweep = *sweep;
    sweep.duration = std::time::Duration::ZERO;
    idle.update(shimmer, DisplayItem::PushHslTextShimmer(sweep));
    assert!(!report_of(&idle).shimmering);
}
