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

fn animated_shader() -> DisplayItem {
    DisplayItem::Shader {
        bounds: Rect {
            x: 10.0,
            y: 10.0,
            w: 60.0,
            h: 40.0,
        },
        program: std::sync::Arc::new(aqua_core::shader::FragmentShader {
            name: "test.clock".into(),
            compiled: None,
            hlsl: "float4 shade() : SV_Target { return 1.0; }".into(),
            entry: "shade".into(),
            reference: None,
        }),
        parameters: std::sync::Arc::from([0.0f32; 4]),
        animated: true,
    }
}

fn shader_clock(commands: &[PaintCommand]) -> f32 {
    commands
        .iter()
        .find_map(|command| match command {
            PaintCommand::PushCustomEffect { spec, .. } => Some(spec.params[2]),
            _ => None,
        })
        .expect("a shader pass")
}

#[test]
fn reduced_motion_stops_the_clock_of_animated_shaders() {
    let scene = scene_of(vec![animated_shader()]);
    let mut lowering = lowering();
    let (_, _, running) = lowering.commands(&scene, SIZE, 1.0, Instant::from_secs_f64(1.0));
    assert!(running.shader_animation);
    lowering.set_reduced_motion(true);
    let (first, _, still) = lowering.commands(&scene, SIZE, 1.0, Instant::from_secs_f64(2.0));
    let (second, _, _) = lowering.commands(&scene, SIZE, 1.0, Instant::from_secs_f64(3.5));
    assert!(!still.shader_animation);
    assert_eq!(shader_clock(&first), shader_clock(&second));
    assert_eq!(
        aqua::render::host::Repaint::from_report(&still, false, 0.1),
        aqua::render::host::Repaint::Settled
    );
}

fn morphing(target: Rect) -> DisplayItem {
    fn paint(_: Rect, target: Rect, _: &[f32]) -> Vec<DisplayItem> {
        vec![quad_at(target.x, target.y)]
    }
    DisplayItem::Shape {
        bounds: Rect {
            x: 0.0,
            y: 0.0,
            w: 200.0,
            h: 100.0,
        },
        damage: Rect {
            x: 0.0,
            y: 0.0,
            w: 200.0,
            h: 100.0,
        },
        program: std::sync::Arc::new(aqua_core::shape::ShapeProgram {
            name: "test.slide".into(),
            parameters: std::sync::Arc::from([]),
            paint,
        }),
        target,
        transition: aqua_core::shape::ShapeTransition {
            duration: std::time::Duration::from_secs(1),
            easing: [0.0, 0.0, 1.0, 1.0],
            vertical_reveal: false,
        },
    }
}

fn quad_x(commands: &[PaintCommand]) -> f32 {
    commands
        .iter()
        .find_map(|command| match command {
            PaintCommand::Quad(quad) => Some(quad.bounds.x),
            _ => None,
        })
        .expect("a quad")
}

#[test]
fn reduced_motion_lands_a_shape_on_its_target_without_morphing() {
    let resting = Rect {
        x: 10.0,
        y: 10.0,
        w: 20.0,
        h: 20.0,
    };
    let moved = Rect {
        x: 120.0,
        ..resting
    };
    let mut scene = Scene::new();
    let shape = scene.insert(morphing(resting));
    let mut lowering = lowering().with_reduced_motion(true);
    lowering.commands(&scene, SIZE, 1.0, Instant::from_secs_f64(1.0));
    scene.update(shape, morphing(moved));
    let (commands, _, report) = lowering.commands(&scene, SIZE, 1.0, Instant::from_secs_f64(1.1));
    assert_eq!(quad_x(&commands), 120.0);
    assert!(!report.shape_animation);
    assert!(report.moving_shapes.is_empty());
}

#[test]
fn reduced_motion_skips_snapshot_transitions() {
    let mut lowering = lowering().with_reduced_motion(true);
    lowering.begin_transition(aqua::render::transition::Settings {
        duration: std::time::Duration::from_millis(200),
        band: 0.2,
        tint: [0.0; 4],
        sweep: aqua::render::transition::Sweep::Soft,
    });
    assert!(!lowering.transition_active());
    let mut moving = self::lowering();
    moving.begin_transition(aqua::render::transition::Settings {
        duration: std::time::Duration::from_millis(200),
        band: 0.2,
        tint: [0.0; 4],
        sweep: aqua::render::transition::Sweep::Soft,
    });
    assert!(moving.transition_active());
    moving.set_reduced_motion(true);
    assert!(!moving.transition_active());
}

fn faded_strengths(content: DisplayItem) -> (Vec<f32>, bool) {
    let scene = scene_of(vec![pulse(1600, 0.4), content, DisplayItem::PopQuadPulse]);
    let mut lowering = lowering();
    let (_, _, first) = lowering.commands(&scene, SIZE, 1.0, Instant::from_secs_f64(0.0));
    assert!(
        first.pulsing,
        "a fully opaque first frame needs a follow-up"
    );
    let (commands, _, report) = lowering.commands(&scene, SIZE, 1.0, Instant::from_secs_f64(0.8));
    let strengths = commands
        .iter()
        .filter_map(|command| match command {
            PaintCommand::PushOpacity(opacity) if *opacity < 1.0 => Some(*opacity),
            _ => None,
        })
        .collect();
    (strengths, report.pulsing)
}

#[test]
fn rectangles_and_icons_inside_a_pulse_breathe_with_it() {
    let icon = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 8 8\"><rect width=\"8\" height=\"8\" fill=\"#ff0000\"/></svg>";
    for content in [
        DisplayItem::Rect {
            bounds: Rect {
                x: 10.0,
                y: 10.0,
                w: 30.0,
                h: 20.0,
            },
            radius: 0.0,
            fill: Oklch::from_hex("#ffffff").unwrap(),
            border_width: 0.0,
            border_color: Oklch::TRANSPARENT,
            shadow: None,
        },
        DisplayItem::SvgMask {
            bounds: Rect {
                x: 10.0,
                y: 10.0,
                w: 16.0,
                h: 16.0,
            },
            source: icon.into(),
            tint: None,
            opacity: 1.0,
        },
    ] {
        let (strengths, pulsing) = faded_strengths(content.clone());
        let [strength] = strengths[..] else {
            panic!("one faded group for {content:?}, got {strengths:?}");
        };
        assert!((0.35..0.6).contains(&strength), "{content:?}: {strength}");
        assert!(pulsing, "{content:?} keeps frames coming");
    }
}

#[test]
fn invisible_groups_suppress_motion_without_swallowing_their_visible_siblings() {
    let mut items = vec![
        DisplayItem::PushOpacity(0.0),
        pulse(1600, 0.4),
        spin(900),
        quad_at(10.0, 10.0),
        DisplayItem::PopSpin,
        DisplayItem::PopQuadPulse,
        DisplayItem::PopOpacity,
    ];
    let hidden = report_of(&scene_of(items.clone()));
    assert!(!hidden.animated());
    items.extend([
        pulse(1600, 0.4),
        quad_at(10.0, 10.0),
        DisplayItem::PopQuadPulse,
    ]);
    let shown = report_of(&scene_of(items));
    assert!(shown.pulsing);
    assert!(!shown.spinning);
}

#[test]
fn a_pulse_may_cross_zero_opacity_and_keep_running() {
    let scene = scene_of(vec![
        pulse(1600, 0.0),
        quad_at(10.0, 10.0),
        DisplayItem::PopQuadPulse,
    ]);
    let mut lowering = lowering();
    alpha_at(&mut lowering, &scene, 0.0);
    let (_, _, trough) = lowering.commands(&scene, SIZE, 1.0, Instant::from_secs_f64(0.8));
    assert!(trough.pulsing);
    assert!(alpha_at(&mut lowering, &scene, 1.6) > 0.99);
}

#[test]
fn a_rotated_pulse_checks_the_clip_and_viewport_in_screen_coordinates() {
    let breathing = |x, y, outer_clip, inner_clip| {
        let mut items = Vec::new();
        if outer_clip {
            items.push(clip_far());
        }
        items.push(DisplayItem::PushTransform(aqua_core::Transform2D {
            a: 0.0,
            b: 1.0,
            c: -1.0,
            d: 0.0,
            tx: x,
            ty: 0.0,
        }));
        if inner_clip {
            items.push(DisplayItem::PushClip {
                bounds: Rect {
                    x: 8.0,
                    y: y - 2.0,
                    w: 24.0,
                    h: 24.0,
                },
                radius: 3.0,
            });
        }
        items.extend([
            pulse(1600, 0.4),
            quad_at(10.0, y),
            DisplayItem::PopQuadPulse,
        ]);
        if inner_clip {
            items.push(DisplayItem::PopClip);
        }
        items.push(DisplayItem::PopTransform);
        if outer_clip {
            items.push(DisplayItem::PopClip);
        }
        report_of(&scene_of(items)).pulsing
    };
    assert!(breathing(80.0, 10.0, false, false));
    assert!(breathing(500.0, 420.0, false, true));
    assert!(!breathing(500.0, 10.0, false, false));
    assert!(!breathing(80.0, 10.0, true, false));
}
