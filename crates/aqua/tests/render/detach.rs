use std::collections::HashSet;

use aqua::render::detach::{snapped, Mirror, MotionLedger, Withheld};
use aqua_core::{DisplayItem, NodeId, Oklch, Point, Rect, Transform2D};
use aqua_motion::{
    AppMotion, Binding, Easing, MotionCommand, MotionKind, MotionValue, Property, ReducedMotion,
};
use aqua_protocol::{Instant, RenderCommand, RenderInput};
use aqua_runtime::{emit_scene_diff, RenderSide};
use aqua_scene::Scene;

fn quad(x: f32) -> DisplayItem {
    DisplayItem::Rect {
        bounds: Rect {
            x,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        },
        radius: 0.0,
        fill: Oklch::BLACK,
        border_width: 0.0,
        border_color: Oklch::BLACK,
        shadow: None,
    }
}

fn step(side: &mut RenderSide, commands: Vec<RenderCommand>, seconds: f64) {
    side.step(RenderInput {
        commands,
        feedback: Vec::new(),
        present_at: Instant::from_secs_f64(seconds),
    });
}

fn drawn(side: &RenderSide) -> Vec<DisplayItem> {
    side.scene()
        .ordered()
        .map(|(_, item)| item.clone())
        .filter(|item| !matches!(item, DisplayItem::HslaBorder { bounds, .. } if bounds.is_empty()))
        .collect()
}

fn items(scene: &Scene, ids: &[NodeId]) -> Vec<(NodeId, DisplayItem)> {
    ids.iter()
        .map(|id| (*id, scene.get(*id).unwrap().clone()))
        .collect()
}

#[test]
fn a_popup_is_drawn_once_by_whichever_window_holds_it() {
    let mut scene = Scene::new();
    scene.insert(quad(0.0));
    let menu = scene.insert(quad(50.0));
    let above = scene.insert(quad(90.0));
    let mut main = RenderSide::new();
    let mut withheld = Withheld::default();
    let sent = vec![RenderCommand::Scene(emit_scene_diff(&mut scene))];
    let first = withheld.filter(HashSet::new(), sent, |_| None);
    step(&mut main, first, 0.0);
    assert_eq!(drawn(&main), [quad(0.0), quad(50.0), quad(90.0)]);

    let taken = withheld.filter(HashSet::from([menu]), Vec::new(), |_| None);
    step(&mut main, taken, 0.1);
    assert_eq!(drawn(&main), [quad(0.0), quad(90.0)]);

    scene.update(menu, quad(60.0));
    scene.update(above, quad(95.0));
    let sent = vec![RenderCommand::Scene(emit_scene_diff(&mut scene))];
    let kept = withheld.filter(HashSet::from([menu]), sent, |_| None);
    step(&mut main, kept, 0.2);
    assert_eq!(drawn(&main), [quad(0.0), quad(95.0)]);

    let returned = withheld.filter(HashSet::new(), Vec::new(), |node| scene.get(node).cloned());
    step(&mut main, returned, 0.3);
    assert_eq!(drawn(&main), [quad(0.0), quad(60.0), quad(95.0)]);
}

#[test]
fn an_item_added_while_its_popup_is_detached_returns_in_paint_order() {
    let mut scene = Scene::new();
    let under = scene.insert(quad(0.0));
    let mut main = RenderSide::new();
    let mut withheld = Withheld::default();
    let sent = vec![RenderCommand::Scene(emit_scene_diff(&mut scene))];
    step(
        &mut main,
        withheld.filter(HashSet::new(), sent, |_| None),
        0.0,
    );
    let menu = scene.insert(quad(50.0));
    let over = scene.insert(quad(90.0));
    scene.set_order(&[under, menu, over]);
    let sent = vec![RenderCommand::Scene(emit_scene_diff(&mut scene))];
    step(
        &mut main,
        withheld.filter(HashSet::from([menu]), sent, |_| None),
        0.1,
    );
    step(
        &mut main,
        withheld.filter(HashSet::new(), Vec::new(), |node| scene.get(node).cloned()),
        0.2,
    );
    assert_eq!(drawn(&main), [quad(0.0), quad(50.0), quad(90.0)]);
}

#[test]
fn the_popup_window_draws_the_menu_from_its_own_corner() {
    let mut scene = Scene::new();
    let first = scene.insert(quad(50.0));
    let second = scene.insert(quad(70.0));
    let mut popup = RenderSide::new();
    let mut mirror = Mirror::default();
    let shift = |x: f32| DisplayItem::PushTransform(Transform2D::translate(-x, -5.0));
    let mut show = |scene: &Scene, ids: &[NodeId], x: f32, at: f64| {
        let diff = mirror.diff(Point::new(x, 5.0), items(scene, ids));
        step(&mut popup, vec![RenderCommand::Scene(diff)], at);
        drawn(&popup)
    };
    assert_eq!(
        show(&scene, &[first, second], 40.0, 0.0),
        [
            shift(40.0),
            quad(50.0),
            quad(70.0),
            DisplayItem::PopTransform
        ]
    );
    let third = scene.insert(quad(60.0));
    assert_eq!(
        show(&scene, &[third, second], 45.0, 0.1),
        [
            shift(45.0),
            quad(60.0),
            quad(70.0),
            DisplayItem::PopTransform
        ]
    );
}

#[test]
fn a_popup_window_that_opens_late_joins_the_entry_animation_where_it_is() {
    let mut scene = Scene::new();
    let fade = scene.insert(DisplayItem::PushOpacity(0.0));
    let close = scene.insert(DisplayItem::PopOpacity);
    let mut motion = AppMotion::new(ReducedMotion::Full);
    let kind = MotionKind::Tween {
        duration_secs: 1.0,
        easing: Easing::Linear,
    };
    let track = motion.spawn(
        None,
        Some(Binding {
            node: fade,
            property: Property::Opacity,
        }),
        MotionValue::Scalar(0.0),
        kind,
        10.0,
    );
    motion
        .set_target(track, MotionValue::Scalar(1.0), 10.0)
        .unwrap();
    let batch: Vec<MotionCommand> = motion.drain_commands();
    let mut ledger = MotionLedger::default();
    batch.iter().for_each(|command| ledger.observe(command));

    let mut mirror = Mirror::default();
    let mut popup = RenderSide::new();
    let mut commands = vec![RenderCommand::Scene(
        mirror.diff(Point::new(0.0, 0.0), items(&scene, &[fade, close])),
    )];
    let mut followed = HashSet::new();
    commands.extend(
        ledger
            .commands_for(&mut followed, |node| mirror.shows(node), &[])
            .into_iter()
            .map(RenderCommand::Motion),
    );
    step(&mut popup, commands, 10.5);
    let opacity = |side: &RenderSide| match side.presented(fade) {
        Some(DisplayItem::PushOpacity(opacity)) => *opacity,
        other => panic!("not an opacity group: {other:?}"),
    };
    assert!((opacity(&popup) - 0.5).abs() < 0.05, "{}", opacity(&popup));
    step(&mut popup, Vec::new(), 11.5);
    assert_eq!(opacity(&popup), 1.0);
}

#[test]
fn popup_frames_cover_their_ink_on_whole_pixels() {
    let ink = Rect::from_edges(10.3, 20.7, 110.2, 90.1);
    let frame = snapped(ink, 1.5);
    for edge in [frame.x, frame.y, frame.right(), frame.bottom()] {
        let pixels = edge * 1.5;
        assert!((pixels - pixels.round()).abs() < 1e-3, "{edge}");
    }
    assert!(frame.x <= ink.x && frame.y <= ink.y);
    assert!(frame.right() >= ink.right() && frame.bottom() >= ink.bottom());
}
