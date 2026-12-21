use aqua_core::{
    DisplayItem, InputEvent, NodeId, Phase, Point, ScrollDelta, ScrollPhase, ScrollSource,
};
use aqua_motion::{Easing, MotionKind, MotionValue, Property};
use aqua_protocol::{Instant, Machine, RenderCommand, RenderInput, RuntimeInput, RuntimeOutput};
use aqua_runtime::{PopupOptions, RenderSide, Runtime};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::ui::{Container, Scroll};
use aqua_ui::overlay_host::PopupMotion;
use aqua_ui::style::{px, Axis, Style};

mod support;

struct Rig {
    runtime: Runtime,
    render: RenderSide,
}

impl Rig {
    fn new(runtime: Runtime) -> Self {
        Self {
            runtime,
            render: RenderSide::new(),
        }
    }

    fn app_frame(&mut self, secs: f64) -> RuntimeOutput {
        let out = support::frame(&mut self.runtime, secs);
        self.deliver(out.render.clone(), secs);
        out
    }

    fn deliver(&mut self, commands: Vec<RenderCommand>, secs: f64) {
        let output = self.render.step(RenderInput {
            commands,
            feedback: Vec::new(),
            present_at: Instant::from_secs_f64(secs),
        });
        for event in output.events {
            self.runtime.step(RuntimeInput::Render(event));
        }
    }

    fn render_only(&mut self, secs: f64) {
        self.deliver(Vec::new(), secs);
    }

    fn wheel(&mut self, secs: f64, lines: f32) -> RuntimeOutput {
        let out = self.runtime.step(support_input(InputEvent::Scroll {
            at: Point::new(20.0, 20.0),
            delta: ScrollDelta::Lines { x: 0.0, y: lines },
            phase: aqua_core::ScrollPhase::NotReported,
            source: aqua_core::ScrollSource::Wheel,
        }));
        self.app_frame(secs);
        out
    }

    fn translations(&self) -> Vec<f32> {
        self.render
            .scene()
            .ordered()
            .filter_map(|(_, item)| match item {
                DisplayItem::PushTransform(t) => Some(t.ty),
                _ => None,
            })
            .collect()
    }

    fn opacities(&self) -> Vec<f32> {
        self.render
            .scene()
            .ordered()
            .filter_map(|(_, item)| match item {
                DisplayItem::PushOpacity(o) => Some(*o),
                _ => None,
            })
            .collect()
    }
}

fn support_input(event: InputEvent) -> RuntimeInput {
    RuntimeInput::Shell(aqua_protocol::ShellEvent::Input {
        window: support::window(),
        event,
    })
}

fn scroller() -> Runtime {
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime
        .mount(|_| {
            Scroll::new()
                .style(Style::new().width(px(200.0)).height(px(100.0)))
                .child(
                    Container::new()
                        .style(
                            Style::new()
                                .axis(Axis::Column)
                                .width(px(200.0))
                                .height(px(2000.0))
                                .flex_shrink(0.0),
                        )
                        .build(),
                )
                .build()
        })
        .unwrap();
    support::resize(&mut runtime, 300.0, 200.0, 1.0);
    runtime
}

fn offset(rig: &Rig) -> f32 {
    let root = rig.runtime.tree().root().unwrap();
    rig.runtime.tree().scroll_offset(root).unwrap().y
}

#[test]
fn mounting_starts_no_motion() {
    let mut rig = Rig::new(scroller());
    rig.app_frame(0.0);
    rig.app_frame(0.016);
    assert!(rig.render.tracks().is_idle());
    assert_eq!(rig.render.tracks().len(), 0);
    assert!(rig.translations().iter().all(|ty| *ty == 0.0));
    assert_eq!(rig.translations().len(), 2);
}

#[test]
fn wheel_moves_the_logical_offset_at_once_and_the_render_side_glides_alone() {
    let mut rig = Rig::new(scroller());
    rig.app_frame(0.0);
    rig.wheel(1.0, 1.0);
    assert!((offset(&rig) - 77.7).abs() < 1e-3);

    let mut previous = f32::MAX;
    let mut samples = Vec::new();
    for step in 0..240 {
        rig.render_only(1.0 + f64::from(step) * (1.0 / 120.0));
        let ty = rig.translations()[0];
        assert!(
            ty <= previous + 1e-4 && ty >= 0.0,
            "monotonic: {ty} after {previous}"
        );
        previous = ty;
        samples.push(ty);
    }
    assert!(
        samples[0] > 60.0,
        "starts near the full distance: {}",
        samples[0]
    );
    assert!(samples[10] < samples[0] * 0.8);
    assert_eq!(*samples.last().unwrap(), 0.0);
    assert!(rig.render.tracks().is_idle());
    assert!((offset(&rig) - 77.7).abs() < 1e-3);
}

#[test]
fn four_quarter_notches_glide_the_same_distance_as_a_whole_notch() {
    let mut rig = Rig::new(scroller());
    rig.app_frame(0.0);
    for step in 0..4 {
        rig.wheel(1.0 + f64::from(step) * 0.03, 0.25);
    }
    assert!((offset(&rig) - 77.7).abs() < 1e-3);
    rig.render_only(1.10);
    let shift = content_shift(&rig);
    assert!(shift.y > 0.0 && shift.y < 77.7);
    rig.render_only(2.0);
    assert_eq!(content_shift(&rig), Point::ZERO);
    assert!((offset(&rig) - 77.7).abs() < 1e-3);
}

#[test]
fn a_second_notch_mid_glide_continues_from_the_presented_position() {
    let mut rig = Rig::new(scroller());
    rig.app_frame(0.0);
    rig.wheel(1.0, 1.0);
    rig.deliver(
        vec![RenderCommand::Viewport {
            size: aqua_core::Size::new(300.0, 200.0),
            scale: 1.25,
        }],
        1.0,
    );
    for step in 1..=12 {
        rig.render_only(1.0 + f64::from(step) / 120.0);
    }
    let before = rig.translations()[0];
    assert!(before > 5.0 && before < 77.0);
    rig.wheel(1.1, 1.0);
    let after = rig.translations()[0];
    assert!(
        (after - (before + 77.7)).abs() < 1.0,
        "{before} then {after}: the presented content must not jump"
    );
    assert!((offset(&rig) - 155.4).abs() < 1e-2);
}

#[test]
fn reduced_motion_scrolls_without_a_glide() {
    let mut rig = Rig::new(scroller());
    rig.runtime.apply_startup_motion_policy(true);
    rig.app_frame(0.0);
    rig.wheel(1.0, 1.0);
    rig.render_only(1.0);
    assert_eq!(rig.translations()[0], 0.0);
    assert!(rig.render.tracks().is_idle());
    assert!((offset(&rig) - 77.7).abs() < 1e-3);
}

#[test]
fn removing_the_scroll_node_disposes_its_track() {
    let mut rig = Rig::new(scroller());
    rig.app_frame(0.0);
    rig.wheel(1.0, 1.0);
    assert_eq!(rig.render.tracks().len(), 1);
    let root = rig.runtime.tree().root().unwrap();
    rig.runtime.tree_mut().remove(root);
    rig.app_frame(1.2);
    assert_eq!(rig.render.tracks().len(), 0);
}

fn popup_rig() -> (Rig, aqua_ui::overlay::OverlayId, NodeId) {
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime.set_viewport(300.0, 200.0, 1.0);
    runtime.mount(|_| Container::new().build()).unwrap();
    support::resize(&mut runtime, 300.0, 200.0, 1.0);
    runtime.build_frame().unwrap();
    let owner = runtime.tree().root().unwrap();
    let popup = runtime
        .open_popup(
            owner,
            Container::new()
                .style(
                    Style::new()
                        .width(px(80.0))
                        .height(px(40.0))
                        .background(aqua_core::Oklch::from_hex("#334455").unwrap()),
                )
                .build(),
            PopupOptions::menu().at(Point::new(10.0, 20.0)),
        )
        .unwrap();
    (Rig::new(runtime), popup, owner)
}

fn fade() -> PopupMotion {
    PopupMotion {
        property: Property::Opacity,
        from: MotionValue::Scalar(0.0),
        to: MotionValue::Scalar(1.0),
        kind: MotionKind::Tween {
            duration_secs: 0.2,
            easing: Easing::Linear,
        },
    }
}

#[test]
fn popup_fade_runs_on_the_render_side_and_completes_through_the_app() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let (mut rig, popup, _) = popup_rig();
    rig.app_frame(0.0);
    assert!(rig.runtime.animate_popup(popup, fade()));
    let done: Rc<RefCell<Vec<aqua_motion::Completion>>> = Rc::default();
    rig.app_frame(1.0);
    let track = rig
        .runtime
        .host()
        .popup_track(popup, Property::Opacity)
        .unwrap();
    let sink = Rc::clone(&done);
    rig.runtime
        .host_mut()
        .tracks_mut()
        .on_complete(track, Box::new(move |c| sink.borrow_mut().push(c)));
    rig.runtime
        .host_mut()
        .tracks_mut()
        .set_target(track, MotionValue::Scalar(1.0), 1.0)
        .unwrap();
    let out = rig.app_frame(1.0);
    assert!(
        out.wake_at.is_none(),
        "the app side schedules nothing while a popup fades"
    );

    assert_eq!(rig.opacities().len(), 1);
    let mut last = -1.0;
    for step in 1..=30 {
        rig.render_only(1.0 + f64::from(step) * 0.01);
        let opacity = rig.opacities()[0];
        assert!(opacity >= last, "monotonic fade");
        last = opacity;
    }
    assert!(last > 0.9);
    rig.render_only(1.5);
    assert_eq!(rig.opacities()[0], 1.0);
    assert_eq!(*done.borrow(), vec![aqua_motion::Completion::Completed]);
}

#[test]
fn popup_first_frame_shows_the_starting_value_not_a_flash_of_the_target() {
    let (mut rig, popup, _) = popup_rig();
    rig.app_frame(0.0);
    rig.runtime.animate_popup(popup, fade());
    rig.app_frame(1.0);
    assert_eq!(rig.opacities(), vec![0.0]);
}

#[test]
fn closing_a_popup_removes_its_track_and_group() {
    use aqua_motion::MotionCommand;

    let (mut rig, popup, _) = popup_rig();
    rig.app_frame(0.0);
    rig.runtime.animate_popup(popup, fade());
    rig.app_frame(1.0);
    assert_eq!(rig.render.tracks().len(), 1);
    let track = rig
        .runtime
        .host()
        .popup_track(popup, Property::Opacity)
        .unwrap();
    assert!(rig.runtime.close_popup(popup));
    assert_eq!(rig.runtime.host().popup_wraps().count(), 0);
    assert_eq!(
        rig.runtime.host_mut().tracks_mut().drain_commands(),
        vec![MotionCommand::Remove { track }]
    );
}

#[test]
fn a_wheel_notch_inside_the_overscan_window_patches_one_scene_item() {
    let mut rig = Rig::new(scroller());
    rig.app_frame(0.0);
    rig.app_frame(0.016);
    let out = rig.wheel(1.0, 1.0);
    let _ = out;
    assert!(rig.runtime.frame_work().tree_scene_reused);
    assert_eq!(rig.runtime.frame_work().scene_items_reconciled, 1);
    assert!((offset(&rig) - 77.7).abs() < 1e-3);
    assert!(rig.translations().contains(&-77.7));
}

#[test]
fn a_wheel_past_the_overscan_window_re_emits_the_scene() {
    let mut rig = Rig::new(scroller());
    rig.app_frame(0.0);
    rig.app_frame(0.016);
    for step in 0..6 {
        rig.wheel(1.0 + f64::from(step), 1.0);
    }
    assert!(!rig.runtime.frame_work().tree_scene_reused);
    assert!(rig
        .translations()
        .iter()
        .any(|ty| (*ty + 466.2).abs() < 1e-2));
}

fn click(rig: &mut Rig, secs: f64, x: f32, y: f32) {
    support::tick(&mut rig.runtime, secs);
    let pointer = aqua_core::PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: aqua_core::PointerKind::Mouse,
        position: Point::new(x, y),
        buttons: 1,
    };
    rig.runtime.step(support_input(InputEvent::PointerDown(
        pointer,
        aqua_core::PointerButton::Primary,
    )));
    rig.runtime.step(support_input(InputEvent::PointerUp(
        aqua_core::PointerEvent {
            buttons: 0,
            ..pointer
        },
        aqua_core::PointerButton::Primary,
    )));
}

#[test]
fn presses_land_on_rows_where_a_wheel_glide_presents_them() {
    let pressed = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    let log = pressed.clone();
    runtime
        .mount(move |_| {
            Scroll::new()
                .style(Style::new().width(px(200.0)).height(px(100.0)))
                .child(
                    Container::new()
                        .style(
                            Style::new()
                                .axis(Axis::Column)
                                .width(px(200.0))
                                .height(px(2000.0))
                                .flex_shrink(0.0),
                        )
                        .children((0..40).map(|row| {
                            let log = log.clone();
                            aqua_ui::element::ui::Button::builder()
                                .style(
                                    Style::new()
                                        .width(px(200.0))
                                        .height(px(50.0))
                                        .flex_shrink(0.0),
                                )
                                .on_activate(move || log.borrow_mut().push(row))
                                .build()
                        }))
                        .build(),
                )
                .build()
        })
        .unwrap();
    support::resize(&mut runtime, 300.0, 200.0, 1.0);
    let mut rig = Rig::new(runtime);
    rig.app_frame(0.0);
    rig.wheel(1.0, 1.0);
    assert!((offset(&rig) - 77.7).abs() < 1e-3);
    click(&mut rig, 1.0, 100.0, 25.0);
    rig.render_only(3.0);
    click(&mut rig, 3.0, 100.0, 25.0);
    assert_eq!(*pressed.borrow(), vec![0, 2]);
}

#[test]
fn presses_on_a_fading_parent_follow_the_rendered_opacity_in_both_directions() {
    let pressed = std::rc::Rc::new(std::cell::Cell::new(0));
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime.set_viewport(300.0, 200.0, 1.0);
    let (shown, set_shown) = runtime.scope().signal(true);
    let count = pressed.clone();
    runtime
        .mount_reactive((shown,), move |(shown,)| {
            let count = count.clone();
            Container::new()
                .style(
                    Style::new()
                        .width(px(100.0))
                        .height(px(80.0))
                        .opacity(if shown { 1.0 } else { 0.0 }),
                )
                .animate(
                    aqua_ui::motion::Animate::new()
                        .opacity(aqua_ui::motion::Motion::tween(1.0, Easing::Linear)),
                )
                .child(
                    aqua_ui::element::ui::Button::builder()
                        .style(Style::new().width(px(100.0)).height(px(80.0)))
                        .on_activate(move || count.set(count.get() + 1))
                        .build(),
                )
                .build()
        })
        .unwrap();
    let mut rig = Rig::new(runtime);
    rig.app_frame(0.0);
    rig.app_frame(0.016);
    set_shown.set(false);
    rig.app_frame(1.0);
    click(&mut rig, 1.5, 25.0, 25.0);
    assert_eq!(pressed.get(), 1);
    rig.render_only(2.1);
    click(&mut rig, 2.1, 25.0, 25.0);
    assert_eq!(pressed.get(), 1);
    set_shown.set(true);
    rig.app_frame(3.0);
    click(&mut rig, 3.0, 25.0, 25.0);
    assert_eq!(pressed.get(), 1);
    click(&mut rig, 3.5, 25.0, 25.0);
    assert_eq!(pressed.get(), 2);
}

#[test]
fn a_popup_enters_hit_testing_when_its_fade_becomes_visible() {
    let (mut rig, popup, _) = popup_rig();
    rig.app_frame(0.0);
    assert!(rig.runtime.animate_popup(popup, fade()));
    rig.app_frame(1.0);
    let root = rig.runtime.host().popup_root(popup).unwrap();
    let at = Point::new(35.0, 35.0);
    let mut target = |time| {
        support::tick(&mut rig.runtime, time);
        rig.runtime.step(support_input(InputEvent::PointerMove(
            aqua_core::PointerEvent {
                detail: aqua_core::PointerDetail::NOT_REPORTED,
                contact: 0,
                kind: aqua_core::PointerKind::Mouse,
                position: at,
                buttons: 0,
            },
        )));
        aqua_ui::events::hit_test(rig.runtime.tree(), at)
    };
    assert_ne!(target(1.0), Some(root));
    assert_eq!(target(1.1), Some(root));
}

#[test]
fn presses_follow_a_translation_the_render_side_is_still_animating() {
    let pressed = std::rc::Rc::new(std::cell::Cell::new(0));
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime.set_viewport(300.0, 200.0, 1.0);
    let (moved, set_moved) = runtime.scope().signal(false);
    let count = pressed.clone();
    runtime
        .mount_reactive((moved,), move |(moved,)| {
            let count = count.clone();
            Container::new()
                .style(Style::new().width(px(300.0)).height(px(200.0)))
                .child(
                    Container::new()
                        .style(Style::new().width(px(50.0)).height(px(50.0)).transform(
                            aqua_core::Transform2D::translate(if moved { 200.0 } else { 0.0 }, 0.0),
                        ))
                        .animate(
                            aqua_ui::motion::Animate::new()
                                .translate(aqua_ui::motion::Motion::tween(1.0, Easing::Linear)),
                        )
                        .child(
                            aqua_ui::element::ui::Button::builder()
                                .style(Style::new().width(px(50.0)).height(px(50.0)))
                                .on_activate(move || count.set(count.get() + 1))
                                .build(),
                        )
                        .build(),
                )
                .build()
        })
        .unwrap();
    let mut rig = Rig::new(runtime);
    rig.app_frame(0.0);
    rig.app_frame(0.016);
    set_moved.set(true);
    rig.app_frame(1.0);
    click(&mut rig, 1.5, 225.0, 25.0);
    assert_eq!(pressed.get(), 0);
    click(&mut rig, 1.5, 125.0, 25.0);
    assert_eq!(pressed.get(), 1);
    rig.render_only(3.0);
    click(&mut rig, 3.0, 225.0, 25.0);
    assert_eq!(pressed.get(), 2);
}

fn hsla(h: f32, s: f32, l: f32) -> aqua_core::Hsla {
    aqua_core::Hsla { h, s, l, a: 1.0 }
}

fn hsla_painted(on: bool) -> aqua_ui::element::Element {
    let (background, border) = match on {
        true => (hsla(0.66, 1.0, 0.5), hsla(0.33, 1.0, 0.5)),
        false => (hsla(0.0, 1.0, 0.5), hsla(0.16, 1.0, 0.5)),
    };
    Container::new()
        .style(Style::new().width(px(300.0)).height(px(200.0)))
        .child(
            Container::new()
                .style(
                    Style::new()
                        .width(px(100.0))
                        .height(px(40.0))
                        .background_paint(aqua_core::BackgroundPaint::Solid(background))
                        .hsla_border(aqua_core::Insets::uniform(2.0), border, false),
                )
                .animate(
                    aqua_ui::motion::Animate::new()
                        .fill(aqua_ui::motion::Motion::tween(1.0, Easing::Linear))
                        .border_color(aqua_ui::motion::Motion::tween(1.0, Easing::Linear)),
                )
                .build(),
        )
        .build()
}

fn hsla_paints(rig: &Rig) -> (Vec<aqua_core::Hsla>, Vec<aqua_core::Hsla>) {
    let mut backgrounds = Vec::new();
    let mut borders = Vec::new();
    for (_, item) in rig.render.scene().ordered() {
        match item {
            DisplayItem::BackgroundPaint {
                background: aqua_core::BackgroundPaint::Solid(color),
                ..
            } => backgrounds.push(*color),
            DisplayItem::HslaBorder { color, .. } => borders.push(*color),
            _ => {}
        }
    }
    (backgrounds, borders)
}

fn rgb(color: aqua_core::Hsla) -> [f32; 3] {
    let [r, g, b, _] = color.to_srgba();
    [r, g, b]
}

fn close(left: [f32; 3], right: [f32; 3]) -> bool {
    left.iter().zip(right).all(|(l, r)| (l - r).abs() < 0.01)
}

#[test]
fn hsla_backgrounds_and_borders_blend_on_the_render_side() {
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime.set_viewport(300.0, 200.0, 1.0);
    let (on, set_on) = runtime.scope().signal(false);
    runtime
        .mount_reactive((on,), |(on,)| hsla_painted(on))
        .unwrap();
    let mut rig = Rig::new(runtime);
    rig.app_frame(0.0);
    rig.app_frame(0.016);
    let (backgrounds, borders) = hsla_paints(&rig);
    assert!(close(rgb(backgrounds[0]), rgb(hsla(0.0, 1.0, 0.5))));
    assert!(close(rgb(borders[0]), rgb(hsla(0.16, 1.0, 0.5))));
    set_on.set(true);
    rig.app_frame(1.0);
    rig.render_only(1.5);
    let (backgrounds, borders) = hsla_paints(&rig);
    let [background] = backgrounds.as_slice() else {
        panic!("one background, got {backgrounds:?}");
    };
    let [border] = borders.as_slice() else {
        panic!("one border, got {borders:?}");
    };
    for (mid, from, to) in [
        (*background, hsla(0.0, 1.0, 0.5), hsla(0.66, 1.0, 0.5)),
        (*border, hsla(0.16, 1.0, 0.5), hsla(0.33, 1.0, 0.5)),
    ] {
        assert!(!close(rgb(mid), rgb(from)) && !close(rgb(mid), rgb(to)));
    }
    rig.render_only(3.0);
    let (backgrounds, borders) = hsla_paints(&rig);
    assert!(close(rgb(backgrounds[0]), rgb(hsla(0.66, 1.0, 0.5))));
    assert!(close(rgb(borders[0]), rgb(hsla(0.33, 1.0, 0.5))));
}

fn outlined(filled: bool) -> aqua_ui::element::Element {
    let fill = match filled {
        true => aqua_core::Oklch::from_hsl(0.0, 1.0, 0.5, 1.0),
        false => aqua_core::Oklch::TRANSPARENT,
    };
    Container::new()
        .style(Style::new().width(px(300.0)).height(px(200.0)))
        .child(
            Container::new()
                .style(
                    Style::new()
                        .width(px(100.0))
                        .height(px(40.0))
                        .corners(aqua_core::CornerRadii {
                            top_left: 6.0,
                            ..aqua_core::CornerRadii::uniform(0.0)
                        })
                        .background(fill)
                        .border(aqua_ui::style::Border {
                            width: 2.0,
                            color: aqua_core::Oklch::from_hsl(220.0, 1.0, 0.5, 1.0),
                        }),
                )
                .animate(
                    aqua_ui::motion::Animate::new()
                        .fill(aqua_ui::motion::Motion::tween(1.0, Easing::Linear)),
                )
                .build(),
        )
        .build()
}

fn fill_alphas(rig: &Rig) -> Vec<f32> {
    rig.render
        .scene()
        .ordered()
        .filter_map(|(_, item)| match item {
            DisplayItem::Quad {
                fill,
                border_widths,
                ..
            } if border_widths.left <= 0.0 => Some(fill.alpha),
            _ => None,
        })
        .collect()
}

#[test]
fn an_outlined_box_fades_its_fill_out_to_transparent() {
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime.set_viewport(300.0, 200.0, 1.0);
    let (filled, set_filled) = runtime.scope().signal(true);
    runtime
        .mount_reactive((filled,), |(filled,)| outlined(filled))
        .unwrap();
    let mut rig = Rig::new(runtime);
    rig.app_frame(0.0);
    rig.app_frame(0.016);
    assert_eq!(fill_alphas(&rig), vec![1.0]);
    set_filled.set(false);
    rig.app_frame(1.0);
    rig.render_only(1.5);
    let [mid] = fill_alphas(&rig)[..] else {
        panic!("one fill");
    };
    assert!(mid > 0.1 && mid < 0.9, "mid-fade alpha {mid}");
    rig.render_only(3.0);
    assert!(fill_alphas(&rig).iter().all(|alpha| *alpha < 0.01));
}

fn swipe(rig: &mut Rig, secs: f64, y: f32, source: ScrollSource) {
    support::tick(&mut rig.runtime, secs);
    rig.runtime.step(support_input(InputEvent::Scroll {
        at: Point::new(20.0, 20.0),
        delta: ScrollDelta::Pixels { x: 0.0, y },
        phase: aqua_core::ScrollPhase::NotReported,
        source,
    }));
}

fn pixels(rig: &mut Rig, secs: f64, x: f32, y: f32) {
    phased_pixels(rig, secs, x, y, ScrollPhase::NotReported);
}

fn phased_pixels(rig: &mut Rig, secs: f64, x: f32, y: f32, phase: ScrollPhase) {
    support::tick(&mut rig.runtime, secs);
    rig.runtime.step(support_input(InputEvent::Scroll {
        at: Point::new(20.0, 20.0),
        delta: ScrollDelta::Pixels { x, y },
        phase,
        source: ScrollSource::Fingers,
    }));
}

fn content_shift(rig: &Rig) -> Point {
    rig.render
        .scene()
        .ordered()
        .find_map(|(_, item)| match item {
            DisplayItem::PushTransform(t) => Some(Point::new(t.tx, t.ty)),
            _ => None,
        })
        .unwrap()
}

fn physics(
    overscroll: aqua_ui::scroll_gesture::Overscroll,
    momentum: aqua_ui::scroll_gesture::Momentum,
) -> aqua_ui::scroll_gesture::ScrollPhysics {
    aqua_ui::scroll_gesture::ScrollPhysics {
        overscroll,
        momentum,
    }
}

#[test]
fn horizontal_wheel_notches_glide_like_vertical_ones() {
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime
        .mount(|_| {
            Scroll::new()
                .style(Style::new().width(px(200.0)).height(px(100.0)))
                .child(
                    Container::new()
                        .style(
                            Style::new()
                                .width(px(2000.0))
                                .height(px(100.0))
                                .flex_shrink(0.0),
                        )
                        .build(),
                )
                .build()
        })
        .unwrap();
    support::resize(&mut runtime, 300.0, 200.0, 1.0);
    let mut rig = Rig::new(runtime);
    rig.app_frame(0.0);
    rig.runtime.step(support_input(InputEvent::Scroll {
        at: Point::new(20.0, 20.0),
        delta: ScrollDelta::Lines { x: 1.0, y: 0.0 },
        phase: aqua_core::ScrollPhase::NotReported,
        source: aqua_core::ScrollSource::Wheel,
    }));
    rig.app_frame(1.0);
    let root = rig.runtime.tree().root().unwrap();
    let logical = rig.runtime.tree().scroll_offset(root).unwrap();
    assert!((logical.x - 77.7).abs() < 1e-3 && logical.y == 0.0);
    rig.render_only(1.02);
    let shift = content_shift(&rig);
    assert!(shift.x > 0.0 && shift.x < 77.7 && shift.y == 0.0);
    rig.render_only(3.0);
    assert_eq!(content_shift(&rig), Point::ZERO);
}

#[test]
fn elastic_physics_pulls_the_content_past_its_edge_and_springs_it_back() {
    use aqua_ui::scroll_gesture::{Momentum, Overscroll};
    let mut rig = Rig::new(scroller());
    rig.runtime
        .tree_mut()
        .set_scroll_physics(physics(Overscroll::Elastic, Momentum::System));
    rig.app_frame(0.0);
    pixels(&mut rig, 1.0, 0.0, -20.0);
    rig.app_frame(1.0);
    assert_eq!(offset(&rig), 0.0);
    let pulled = content_shift(&rig).y;
    assert!(pulled > 5.0 && pulled < 20.0, "{pulled}");
    rig.render_only(1.05);
    assert!(content_shift(&rig).y < pulled);
    rig.render_only(3.0);
    assert_eq!(content_shift(&rig), Point::ZERO);

    rig.runtime
        .tree_mut()
        .set_scroll_physics(physics(Overscroll::Clamp, Momentum::System));
    pixels(&mut rig, 5.0, 0.0, -20.0);
    rig.app_frame(5.0);
    assert_eq!(content_shift(&rig), Point::ZERO);
}

fn flung() -> (Rig, f32) {
    use aqua_ui::scroll_gesture::{Momentum, Overscroll};
    let mut rig = Rig::new(scroller());
    rig.runtime
        .tree_mut()
        .set_scroll_physics(physics(Overscroll::Clamp, Momentum::Synthesized));
    rig.app_frame(0.0);
    for step in 0..6 {
        pixels(&mut rig, 1.0 + f64::from(step) * 0.01, 0.0, 12.0);
    }
    let lifted = offset(&rig);
    assert!((lifted - 72.0).abs() < 1e-3);
    rig.app_frame(1.2);
    (rig, lifted)
}

#[test]
fn a_reported_touchpad_contact_waits_for_release_before_coasting() {
    use aqua_ui::scroll_gesture::{Momentum, Overscroll};
    let mut rig = Rig::new(scroller());
    rig.runtime
        .tree_mut()
        .set_scroll_physics(physics(Overscroll::Clamp, Momentum::Synthesized));
    rig.app_frame(0.0);
    let contact = ScrollPhase::Contact;
    phased_pixels(&mut rig, 1.0, 0.0, 12.0, contact(Phase::Began));
    phased_pixels(&mut rig, 1.01, 0.0, 12.0, contact(Phase::Changed));
    rig.app_frame(1.5);
    assert_eq!(offset(&rig), 24.0);
    phased_pixels(&mut rig, 1.51, 0.0, 12.0, contact(Phase::Changed));
    phased_pixels(&mut rig, 1.52, 0.0, 12.0, contact(Phase::Changed));
    phased_pixels(&mut rig, 1.53, 0.0, 0.0, contact(Phase::Ended));
    rig.app_frame(1.54);
    assert!(offset(&rig) > 200.0);
    assert!(content_shift(&rig).y > 100.0);
}

#[test]
fn platform_momentum_never_starts_a_second_coast() {
    use aqua_ui::scroll_gesture::{Momentum, Overscroll};
    let mut rig = Rig::new(scroller());
    rig.runtime
        .tree_mut()
        .set_scroll_physics(physics(Overscroll::Clamp, Momentum::Synthesized));
    rig.app_frame(0.0);
    for (time, delta, phase) in [
        (1.0, 12.0, ScrollPhase::Contact(Phase::Began)),
        (1.01, 12.0, ScrollPhase::Contact(Phase::Changed)),
        (1.02, 0.0, ScrollPhase::Contact(Phase::Ended)),
        (1.02, 0.0, ScrollPhase::Momentum(Phase::Began)),
        (1.03, 10.0, ScrollPhase::Momentum(Phase::Changed)),
        (1.04, 8.0, ScrollPhase::Momentum(Phase::Changed)),
        (1.05, 6.0, ScrollPhase::Momentum(Phase::Ended)),
    ] {
        phased_pixels(&mut rig, time, 0.0, delta, phase);
    }
    rig.app_frame(1.5);
    assert_eq!(offset(&rig), 48.0);
    assert_eq!(content_shift(&rig), Point::ZERO);
    assert!(rig.runtime.tree().latched_scroller().is_none());
}

#[test]
fn a_quick_finger_lift_coasts_on_with_synthesized_momentum() {
    let (mut rig, lifted) = flung();
    let coasted = offset(&rig) - lifted;
    assert!(coasted > 300.0 && coasted < 500.0, "{coasted}");
    let start = content_shift(&rig).y;
    assert!(start > coasted * 0.8, "{start}");
    rig.render_only(1.4);
    let mid = content_shift(&rig).y;
    assert!(mid > 0.0 && mid < start);
    rig.render_only(4.0);
    assert_eq!(content_shift(&rig), Point::ZERO);
}

#[test]
fn touching_down_mid_coast_stops_the_content_where_it_is_shown() {
    let (mut rig, _) = flung();
    let target = offset(&rig);
    rig.render_only(1.4);
    let shown = target - content_shift(&rig).y;
    support::tick(&mut rig.runtime, 1.4);
    let pointer = aqua_core::PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: aqua_core::PointerKind::Touch,
        position: Point::new(20.0, 20.0),
        buttons: 1,
    };
    rig.runtime.step(support_input(InputEvent::PointerDown(
        pointer,
        aqua_core::PointerButton::Primary,
    )));
    rig.app_frame(1.4);
    assert!(
        (offset(&rig) - shown).abs() < 1.0,
        "{} vs {shown}",
        offset(&rig)
    );
    assert_eq!(content_shift(&rig), Point::ZERO);
}

#[test]
fn touch_pans_and_wheels_never_coast_on_synthesized_momentum() {
    use aqua_ui::scroll_gesture::{Momentum, Overscroll};
    for source in [ScrollSource::Touch, ScrollSource::Wheel] {
        let mut rig = Rig::new(scroller());
        rig.runtime
            .tree_mut()
            .set_scroll_physics(physics(Overscroll::Clamp, Momentum::Synthesized));
        rig.app_frame(0.0);
        for step in 0..6 {
            swipe(&mut rig, 1.0 + f64::from(step) * 0.01, 2.0, source);
        }
        let held = offset(&rig);
        rig.app_frame(1.2);
        rig.app_frame(1.5);
        assert_eq!(offset(&rig), held, "{source:?}");
        assert_eq!(content_shift(&rig), Point::ZERO, "{source:?}");
    }
}

fn nested_scrollers() -> Runtime {
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime
        .mount(|_| {
            Scroll::new()
                .style(
                    Style::new()
                        .axis(Axis::Column)
                        .width(px(200.0))
                        .height(px(200.0)),
                )
                .child(
                    Scroll::new()
                        .style(
                            Style::new()
                                .width(px(200.0))
                                .height(px(100.0))
                                .flex_shrink(0.0),
                        )
                        .child(
                            Container::new()
                                .style(
                                    Style::new()
                                        .width(px(200.0))
                                        .height(px(300.0))
                                        .flex_shrink(0.0),
                                )
                                .build(),
                        )
                        .build(),
                )
                .child(
                    Container::new()
                        .style(
                            Style::new()
                                .width(px(200.0))
                                .height(px(600.0))
                                .flex_shrink(0.0),
                        )
                        .build(),
                )
                .build()
        })
        .unwrap();
    support::resize(&mut runtime, 300.0, 200.0, 1.0);
    runtime
}

#[test]
fn a_pause_inside_a_touchpad_swipe_keeps_it_on_the_inner_scroller() {
    use aqua_ui::scroll_gesture::{Momentum, Overscroll};
    let mut rig = Rig::new(nested_scrollers());
    rig.runtime
        .tree_mut()
        .set_scroll_physics(physics(Overscroll::Clamp, Momentum::Synthesized));
    rig.app_frame(0.0);
    let outer = rig.runtime.tree().root().unwrap();
    let inner = rig.runtime.tree().get(outer).unwrap().children[0];
    rig.runtime
        .tree_mut()
        .scroll_to(inner, Point::new(0.0, 196.0));
    for step in 0..4 {
        pixels(&mut rig, 1.0 + f64::from(step) * 0.016, 0.0, 1.0);
    }
    rig.app_frame(1.1);
    rig.app_frame(1.15);
    pixels(&mut rig, 1.15, 0.0, 6.0);
    pixels(&mut rig, 1.166, 0.0, 6.0);
    rig.app_frame(1.17);
    let scroll = |node| rig.runtime.tree().scroll_offset(node).unwrap().y;
    assert_eq!(scroll(inner), 200.0);
    assert_eq!(scroll(outer), 0.0);
}
