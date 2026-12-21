use aqua::render::lower::Lowering;
use aqua_core::geometry::{CornerRadii, Insets, Rect};
use aqua_core::scene::{DisplayItem, QuadPulse, Spin};
use aqua_core::{Oklch, Size};
use aqua_graph::PaintCommand;
use aqua_protocol::Instant;
use aqua_scene::Scene;
use aqua_text::{SharedFonts, SharedRuns};
use aqua_transport::{LowerContext, Lowered, Lowering as _};

const SIZE: Size = Size { w: 200.0, h: 100.0 };
const SCALE: f32 = 1.5;

fn quad(bounds: Rect, fill: &str) -> DisplayItem {
    DisplayItem::Quad {
        bounds,
        corners: CornerRadii::uniform(bounds.w * 0.5),
        fill: Oklch::from_hex(fill).unwrap(),
        border_widths: Insets::uniform(0.0),
        border_color: Oklch::TRANSPARENT,
        dashed: false,
    }
}

fn dot() -> Rect {
    Rect {
        x: 20.0,
        y: 30.0,
        w: 6.0,
        h: 6.0,
    }
}

fn scene(items: Vec<DisplayItem>) -> Scene {
    let mut scene = Scene::new();
    items.into_iter().for_each(|item| {
        scene.insert(item);
    });
    scene
}

fn pulsing(dot_fill: &str) -> Vec<DisplayItem> {
    vec![
        DisplayItem::PushQuadPulse(QuadPulse {
            start_ms: 0,
            period_ms: 1600,
            min_opacity: 0.4,
        }),
        quad(dot(), dot_fill),
        DisplayItem::PopQuadPulse,
    ]
}

fn background() -> DisplayItem {
    quad(
        Rect {
            x: 0.0,
            y: 0.0,
            w: 200.0,
            h: 100.0,
        },
        "#101010",
    )
}

fn lower(lowering: &mut Lowering, scene: &Scene, seconds: f64) -> Lowered {
    aqua_transport::Lowering::lower(
        lowering,
        scene,
        &LowerContext {
            size: SIZE,
            scale: SCALE,
            now: Instant::from_secs_f64(seconds),
        },
    )
}

fn lifting() -> Lowering {
    let mut lowering = Lowering::new(SharedFonts::new(), SharedRuns::new());
    lowering.lift_pulses(true);
    lowering
}

fn quads(commands: &[PaintCommand]) -> Vec<aqua_graph::Quad> {
    commands
        .iter()
        .filter_map(|command| match command {
            PaintCommand::Quad(quad) => Some(*quad),
            _ => None,
        })
        .collect()
}

#[test]
fn a_pulse_nothing_paints_over_leaves_the_frame_for_a_compositor_layer_drawn_at_full_strength() {
    let mut items = vec![background()];
    items.extend(pulsing("#33cc66"));
    let scene = scene(items);
    let mut lowering = lifting();

    let lowered = lower(&mut lowering, &scene, 0.8);

    assert_eq!(
        quads(&lowered.commands).len(),
        1,
        "only the background stays in the frame"
    );
    assert!(
        !lowering.last_report().pulsing,
        "the frame no longer animates for the pulse"
    );
    let [layer] = lowered.layers.as_slice() else {
        panic!("one compositor layer, got {:?}", lowered.layers);
    };
    let device = Rect {
        x: dot().x * SCALE,
        y: dot().y * SCALE,
        w: dot().w * SCALE,
        h: dot().h * SCALE,
    };
    assert!(layer.origin[0] as f32 <= device.x && layer.origin[1] as f32 <= device.y);
    assert!(
        (layer.origin[0] as f32 + layer.extent.width as f32) >= device.right()
            && (layer.origin[1] as f32 + layer.extent.height as f32) >= device.bottom()
    );
    let [painted] = quads(&layer.commands)[..] else {
        panic!("the dot is the layer's only quad");
    };
    assert!(
        (painted.fill.alpha - 1.0).abs() < 1e-6,
        "the compositor applies the breathing, not the pixels"
    );
    assert!(
        painted.bounds.x >= 0.0 && painted.bounds.y >= 0.0,
        "layer content sits at the layer origin"
    );
    let aqua_transport::LayerMotion::Breathing(breathing) = layer.motion else {
        panic!("a pulse layer breathes, got {:?}", layer.motion);
    };
    assert_eq!(breathing.period_ms, 1600);
    assert!((breathing.floor - 0.4).abs() < 1e-6);
}

#[test]
fn a_pulse_wrapping_its_dot_in_a_translation_and_a_full_opacity_group_still_lifts() {
    let scene = scene(vec![
        background(),
        DisplayItem::PushQuadPulse(QuadPulse {
            start_ms: 0,
            period_ms: 1600,
            min_opacity: 0.4,
        }),
        DisplayItem::PushTransform(aqua_core::Transform2D::translate(10.0, 5.0)),
        DisplayItem::PushOpacity(1.0),
        quad(dot(), "#33cc66"),
        DisplayItem::PopOpacity,
        DisplayItem::PopTransform,
        DisplayItem::PopQuadPulse,
    ]);
    let mut lowering = lifting();

    let lowered = lower(&mut lowering, &scene, 0.8);

    assert_eq!(
        quads(&lowered.commands).len(),
        1,
        "only the background stays in the frame"
    );
    assert!(!lowering.last_report().pulsing);
    let [layer] = lowered.layers.as_slice() else {
        panic!("one compositor layer, got {:?}", lowered.layers);
    };
    let moved = (dot().x + 10.0) * SCALE;
    assert!(
        layer.origin[0] as f32 <= moved
            && layer.origin[0] as f32 + layer.extent.width as f32 >= moved + dot().w * SCALE,
        "the layer covers the translated dot"
    );
}

#[test]
fn a_pulse_wrapping_its_dot_in_a_faded_group_stays_in_the_frame() {
    let scene = scene(vec![
        background(),
        DisplayItem::PushQuadPulse(QuadPulse {
            start_ms: 0,
            period_ms: 1600,
            min_opacity: 0.4,
        }),
        DisplayItem::PushOpacity(0.5),
        quad(dot(), "#33cc66"),
        DisplayItem::PopOpacity,
        DisplayItem::PopQuadPulse,
    ]);
    let mut lowering = lifting();

    let lowered = lower(&mut lowering, &scene, 0.8);

    assert!(lowered.layers.is_empty());
    assert!(lowering.last_report().pulsing);
}

#[test]
fn a_pulse_under_a_zoom_lifts_and_its_layer_covers_the_zoomed_dot() {
    for (outside, inside) in [(2.0, 1.0), (1.0, 2.0)] {
        let zoom = |by: f32| DisplayItem::PushTransform(aqua_core::Transform2D::scale(by, by));
        let scene = scene(vec![
            background(),
            zoom(outside),
            DisplayItem::PushQuadPulse(QuadPulse {
                start_ms: 0,
                period_ms: 1600,
                min_opacity: 0.4,
            }),
            zoom(inside),
            quad(dot(), "#33cc66"),
            DisplayItem::PopTransform,
            DisplayItem::PopQuadPulse,
            DisplayItem::PopTransform,
        ]);
        let mut lowering = lifting();

        let lowered = lower(&mut lowering, &scene, 0.8);

        assert!(!lowering.last_report().pulsing);
        let [layer] = lowered.layers.as_slice() else {
            panic!("one compositor layer, got {:?}", lowered.layers);
        };
        let [painted] = quads(&layer.commands)[..] else {
            panic!("the dot is the layer's only quad");
        };
        let zoomed = 2.0 * SCALE;
        assert!(
            (painted.bounds.w - dot().w * zoomed).abs() < 1e-3,
            "{painted:?}"
        );
        let left = layer.origin[0] as f32 + painted.bounds.x;
        assert!((left - dot().x * zoomed).abs() < 1e-3, "{layer:?}");
    }
}

#[test]
fn a_pulse_that_later_content_overlaps_keeps_breathing_inside_the_frame() {
    let mut items = vec![background()];
    items.extend(pulsing("#33cc66"));
    items.push(quad(
        Rect {
            x: 22.0,
            y: 28.0,
            w: 40.0,
            h: 20.0,
        },
        "#202020",
    ));
    let scene = scene(items);
    let mut lowering = lifting();

    lower(&mut lowering, &scene, 0.0);
    let lowered = lower(&mut lowering, &scene, 0.8);

    assert!(lowered.layers.is_empty());
    assert!(lowering.last_report().pulsing);
    let dot_alpha = quads(&lowered.commands)
        .iter()
        .find(|quad| (quad.bounds.x - dot().x * SCALE).abs() < 1.0)
        .map(|quad| quad.fill.alpha)
        .expect("the dot is drawn in the frame");
    assert!(
        (dot_alpha - 0.4).abs() < 1e-3,
        "half a period in, the frame draws the dot at its floor"
    );
}

#[test]
fn a_clipped_pulse_carries_its_clip_to_the_compositor() {
    let clip = Rect {
        x: 0.0,
        y: 0.0,
        w: 23.0,
        h: 100.0,
    };
    let mut items = vec![DisplayItem::PushClip {
        bounds: clip,
        radius: 0.0,
    }];
    items.extend(pulsing("#33cc66"));
    items.push(DisplayItem::PopClip);
    let mut lowering = lifting();

    let lowered = lower(&mut lowering, &scene(items), 0.0);

    let [layer] = lowered.layers.as_slice() else {
        panic!("one compositor layer, got {:?}", lowered.layers);
    };
    let [left, top, right, bottom] = layer.clip.expect("the clip travels with the layer");
    assert_eq!((left, top), (0, 0));
    assert_eq!(right, (clip.right() * SCALE).ceil() as i32);
    assert_eq!(bottom, (clip.bottom() * SCALE).ceil() as i32);
}

fn rounded(clip: Rect, opacity: f32) -> Vec<DisplayItem> {
    let mut items = vec![
        DisplayItem::PushClip {
            bounds: clip,
            radius: 8.0,
        },
        DisplayItem::PushOpacity(opacity),
    ];
    items.extend(pulsing("#33cc66"));
    items.extend([DisplayItem::PopOpacity, DisplayItem::PopClip]);
    items
}

#[test]
fn a_pulse_inside_a_rounded_faded_panel_lifts_with_the_panel_fade_baked_in() {
    let panel = Rect {
        x: 0.0,
        y: 0.0,
        w: 120.0,
        h: 90.0,
    };
    let mut lowering = lifting();

    let lowered = lower(&mut lowering, &scene(rounded(panel, 0.5)), 0.0);

    let [layer] = lowered.layers.as_slice() else {
        panic!("one compositor layer, got {:?}", lowered.layers);
    };
    assert!(layer
        .commands
        .iter()
        .any(|command| matches!(command, PaintCommand::PushOpacity(opacity) if (opacity - 0.5).abs() < 1e-6)));
    let [painted] = quads(&layer.commands)[..] else {
        panic!("the dot is the layer's only quad");
    };
    assert!((painted.fill.alpha - 1.0).abs() < 1e-6);
    assert!(!lowering.last_report().pulsing);
}

#[test]
fn a_pulse_in_a_rounded_corner_lifts_with_the_corner_cut_into_its_layer() {
    let tight = Rect {
        x: 16.0,
        y: 26.0,
        w: 80.0,
        h: 60.0,
    };
    let mut lowering = lifting();
    let lowered = lower(&mut lowering, &scene(rounded(tight, 1.0)), 0.0);
    let [layer] = lowered.layers.as_slice() else {
        panic!("one compositor layer, got {:?}", lowered.layers);
    };
    let Some(PaintCommand::PushRoundedClip { rect, radius }) = layer.commands.first() else {
        panic!("the corner opens the layer, got {:?}", layer.commands);
    };
    assert!((radius - 8.0 * SCALE).abs() < 1e-3);
    assert!((layer.origin[0] as f32 + rect.x - tight.x * SCALE).abs() < 1e-3);
    assert!(matches!(layer.commands.last(), Some(PaintCommand::PopClip)));
    assert!(!lowering.last_report().pulsing);
}

#[test]
fn a_spinner_in_a_rounded_corner_or_a_pulse_without_compositor_support_stays_in_the_frame() {
    let mut items = vec![DisplayItem::PushClip {
        bounds: Rect {
            x: 36.0,
            y: 16.0,
            w: 80.0,
            h: 60.0,
        },
        radius: 10.0,
    }];
    items.extend(turning(900));
    items.push(DisplayItem::PopClip);
    let mut lowering = lifting();
    let lowered = lower(&mut lowering, &scene(items), 0.0);
    assert!(
        lowered.layers.is_empty(),
        "the corner would turn with the icon"
    );
    assert!(lowering.last_report().spinning);

    let mut plain = Lowering::new(SharedFonts::new(), SharedRuns::new());
    let lowered = lower(&mut plain, &scene(pulsing("#33cc66")), 0.0);
    assert!(lowered.layers.is_empty());
    assert!(plain.last_report().pulsing);
}

#[test]
fn a_recoloured_dot_produces_new_layer_content_while_an_unchanged_one_does_not() {
    let mut lowering = lifting();
    let green = scene(pulsing("#33cc66"));
    let first = lower(&mut lowering, &green, 0.0);
    let again = lower(&mut lowering, &green, 0.9);
    let red = scene(pulsing("#cc3333"));
    let recoloured = lower(&mut lowering, &red, 1.0);

    assert_eq!(
        first.layers, again.layers,
        "time alone never changes layer content"
    );
    assert_ne!(first.layers[0].commands, recoloured.layers[0].commands);
}

const TURNING_ICON: Rect = Rect {
    x: 40.0,
    y: 20.0,
    w: 24.0,
    h: 24.0,
};

fn turning(period_ms: u32) -> Vec<DisplayItem> {
    vec![
        DisplayItem::PushSpin(Spin {
            center: TURNING_ICON.center(),
            period_ms,
        }),
        DisplayItem::SvgMask {
            bounds: TURNING_ICON,
            source: "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><rect width=\"12\" height=\"12\" fill=\"#fff\"/></svg>".into(),
            tint: None,
            opacity: 1.0,
        },
        DisplayItem::PopSpin,
    ]
}

#[test]
fn a_spinner_nothing_paints_over_turns_in_the_compositor_around_its_own_centre() {
    let mut items = vec![background()];
    items.extend(turning(900));
    let mut lowering = lifting();

    let lowered = lower(&mut lowering, &scene(items), 0.3);

    assert!(
        !lowering.last_report().spinning,
        "the frame no longer animates for the spinner"
    );
    assert!(
        lowered
            .commands
            .iter()
            .all(|command| !matches!(command, PaintCommand::Slug(_))),
        "the icon left the frame"
    );
    let [layer] = lowered.layers.as_slice() else {
        panic!("one compositor layer, got {:?}", lowered.layers);
    };
    let aqua_transport::LayerMotion::Turning { period_ms, center } = layer.motion else {
        panic!("a spinner turns, got {:?}", layer.motion);
    };
    assert_eq!(period_ms, 900);
    let device_center = [
        TURNING_ICON.center().x * SCALE,
        TURNING_ICON.center().y * SCALE,
    ];
    assert!((layer.origin[0] as f32 + center[0] - device_center[0]).abs() < 1e-3);
    assert!((layer.origin[1] as f32 + center[1] - device_center[1]).abs() < 1e-3);
    let corner_reach = TURNING_ICON.w * SCALE * std::f32::consts::FRAC_1_SQRT_2;
    assert!(
        center[0] >= corner_reach
            && center[1] >= corner_reach
            && layer.extent.width as f32 - center[0] >= corner_reach
            && layer.extent.height as f32 - center[1] >= corner_reach,
        "the icon's corners stay inside the layer at every angle: {layer:?}"
    );
    assert!(lowered
        .layers
        .iter()
        .flat_map(|layer| &layer.commands)
        .any(|command| matches!(command, PaintCommand::Slug(_))));
}

#[test]
fn a_spinner_that_later_content_overlaps_turns_inside_the_frame() {
    let mut items = turning(1000);
    items.push(quad(
        Rect {
            x: 50.0,
            y: 30.0,
            w: 30.0,
            h: 30.0,
        },
        "#202020",
    ));
    let mut lowering = lifting();

    lower(&mut lowering, &scene(items), 0.0);

    assert!(lowering.last_report().spinning);
}

#[test]
fn incremental_lift_updates_when_later_content_covers_and_uncovers_a_pulse() {
    let mut s = Scene::new();
    s.insert(background());
    let pulse_id = s.insert(DisplayItem::PushQuadPulse(QuadPulse {
        start_ms: 0,
        period_ms: 1600,
        min_opacity: 0.4,
    }));
    s.insert(quad(dot(), "#33cc66"));
    s.insert(DisplayItem::PopQuadPulse);
    let sibling = s.insert(quad(
        Rect {
            x: 120.0,
            y: 60.0,
            w: 30.0,
            h: 20.0,
        },
        "#202020",
    ));

    let mut lowering = lifting();
    let expected = aqua_transport::LayerKey {
        index: pulse_id.raw().index,
        generation: pulse_id.raw().generation,
    };

    // Initially lifted.
    assert_eq!(lowering.lifted_pulses(&s), vec![expected]);

    // Non-overlapping sibling edit keeps pulse lifted via incremental skip.
    s.update(
        sibling,
        quad(
            Rect {
                x: 130.0,
                y: 60.0,
                w: 30.0,
                h: 20.0,
            },
            "#303030",
        ),
    );
    assert_eq!(lowering.lifted_pulses(&s), vec![expected]);

    // Moving sibling onto the pulse reach must drop the pulse from lifted_pulses.
    s.update(
        sibling,
        quad(
            Rect {
                x: 18.0,
                y: 28.0,
                w: 30.0,
                h: 20.0,
            },
            "#404040",
        ),
    );
    assert!(lowering.lifted_pulses(&s).is_empty());

    // Moving sibling back away from the pulse reach must re-lift the pulse.
    s.update(
        sibling,
        quad(
            Rect {
                x: 140.0,
                y: 60.0,
                w: 30.0,
                h: 20.0,
            },
            "#505050",
        ),
    );
    assert_eq!(lowering.lifted_pulses(&s), vec![expected]);
}

#[test]
fn a_pulse_holding_an_icon_lifts_with_the_icon_in_its_layer() {
    let mut items = vec![background()];
    items.extend([
        DisplayItem::PushQuadPulse(QuadPulse {
            start_ms: 0,
            period_ms: 1600,
            min_opacity: 0.4,
        }),
        quad(dot(), "#33cc66"),
    ]);
    items.extend(
        turning(900)
            .into_iter()
            .filter(|item| matches!(item, DisplayItem::SvgMask { .. })),
    );
    items.push(DisplayItem::PopQuadPulse);
    let mut lowering = lifting();

    let lowered = lower(&mut lowering, &scene(items), 0.8);

    assert!(!lowering.last_report().pulsing);
    assert_eq!(
        quads(&lowered.commands).len(),
        1,
        "only the background stays"
    );
    let [layer] = lowered.layers.as_slice() else {
        panic!("one compositor layer, got {:?}", lowered.layers);
    };
    assert_eq!(quads(&layer.commands).len(), 1);
    assert!(layer
        .commands
        .iter()
        .any(|command| matches!(command, PaintCommand::Slug(_) | PaintCommand::Image(_))));
    assert!(layer.extent.width as f32 >= (TURNING_ICON.right() - dot().x) * SCALE);
}

#[test]
fn a_lifted_spinner_keeps_its_layer_through_a_repaint_elsewhere() {
    let mut items = vec![background()];
    items.extend(turning(900));
    let scene = scene(items);
    let mut lowering = lifting();
    let whole = lower(&mut lowering, &scene, 0.0);
    lowering.set_cull(Some(Rect {
        x: 150.0,
        y: 70.0,
        w: 20.0,
        h: 20.0,
    }));

    let partial = lower(&mut lowering, &scene, 0.1);

    assert_eq!(partial.layers, whole.layers);
}

#[test]
fn the_compositor_never_runs_static_or_hidden_cycles() {
    let mut fixed = vec![turning(0)];
    for (period_ms, min_opacity) in [(0, 0.4), (900, 1.0)] {
        fixed.push(vec![
            DisplayItem::PushQuadPulse(QuadPulse {
                start_ms: 0,
                period_ms,
                min_opacity,
            }),
            quad(dot(), "#33cc66"),
            DisplayItem::PopQuadPulse,
        ]);
    }
    for items in fixed {
        let mut lowering = lifting();
        let frame = lower(&mut lowering, &scene(items), 0.0);
        assert!(frame.layers.is_empty());
        assert!(!frame.commands.is_empty());
        assert!(!lowering.last_report().animated());
    }
    for (open, close) in [
        (DisplayItem::PushOpacity(0.0), DisplayItem::PopOpacity),
        (
            DisplayItem::PushTransform(aqua_core::Transform2D::translate(400.0, 0.0)),
            DisplayItem::PopTransform,
        ),
    ] {
        let mut items = vec![open];
        items.extend(pulsing("#33cc66"));
        items.push(close);
        let mut lowering = lifting();
        let frame = lower(&mut lowering, &scene(items), 0.0);
        assert!(frame.layers.is_empty());
        assert!(!lowering.last_report().animated());
    }
}
