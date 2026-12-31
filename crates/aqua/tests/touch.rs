use std::time::Duration;

use aqua::touch::TouchGestures;
use aqua_core::{
    InputEvent, Point, PointerButton, PointerDetail, PointerEvent, PointerKind, TextExit,
    TouchTarget,
};
use aqua_protocol::Instant;

fn finger(y: f32, buttons: u8) -> PointerEvent {
    PointerEvent {
        contact: 7,
        kind: PointerKind::Touch,
        position: Point::new(40.0, y),
        buttons,
        detail: PointerDetail::NOT_REPORTED,
    }
}

fn at(millis: u64) -> Instant {
    Instant::ZERO + Duration::from_millis(millis)
}

struct Finger {
    gestures: TouchGestures,
    target: TouchTarget,
}

impl Finger {
    fn over(target: TouchTarget) -> Self {
        Self {
            gestures: TouchGestures::default(),
            target,
        }
    }

    fn down(&mut self, y: f32, millis: u64) -> Vec<InputEvent> {
        let target = self.target;
        self.gestures.input(
            &InputEvent::PointerDown(finger(y, 1), PointerButton::Primary),
            at(millis),
            |_| target,
        )
    }

    fn slide(&mut self, y: f32, millis: u64) -> Vec<InputEvent> {
        let target = self.target;
        self.gestures
            .input(&InputEvent::PointerMove(finger(y, 1)), at(millis), |_| {
                target
            })
    }

    fn up(&mut self, y: f32, millis: u64) -> Vec<InputEvent> {
        let target = self.target;
        self.gestures.input(
            &InputEvent::PointerUp(finger(y, 0), PointerButton::Primary),
            at(millis),
            |_| target,
        )
    }

    fn coast(&mut self) -> f32 {
        let mut travelled = 0.0;
        while let Some(deadline) = self.gestures.deadline() {
            travelled += scrolled(&self.gestures.advance(deadline));
        }
        travelled
    }
}

fn scrolled(events: &[InputEvent]) -> f32 {
    events
        .iter()
        .map(|event| match event {
            InputEvent::Scroll { delta, .. } => delta.logical().y,
            other => panic!("a pan only scrolls, got {other:?}"),
        })
        .sum()
}

fn presses(events: &[InputEvent]) -> Vec<(PointerKind, PointerButton)> {
    events
        .iter()
        .filter_map(|event| match event {
            InputEvent::PointerDown(pointer, button) => Some((pointer.kind, *button)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_quick_tap_presses_and_releases_under_the_finger() {
    let mut finger = Finger::over(TouchTarget::Scroll);
    assert!(finger.down(100.0, 0).is_empty());
    let tapped = finger.up(102.0, 60);
    assert_eq!(
        presses(&tapped),
        [(PointerKind::Touch, PointerButton::Primary)]
    );
    assert!(matches!(tapped[1], InputEvent::PointerUp(..)));
    assert_eq!(finger.gestures.deadline(), None);
}

#[test]
fn a_pan_never_presses_what_it_started_on() {
    let mut finger = Finger::over(TouchTarget::Scroll);
    finger.down(300.0, 0);
    assert!(finger.slide(280.0, 16).is_empty());
    let travelled = scrolled(&finger.slide(255.0, 32)) + scrolled(&finger.slide(230.0, 48));
    assert!((travelled - 50.0).abs() < 0.1, "{travelled}");
    assert!(finger.up(230.0, 200).is_empty());
    assert_eq!(finger.gestures.deadline(), None);
}

#[test]
fn a_pan_after_the_press_was_shown_takes_the_press_back() {
    let mut finger = Finger::over(TouchTarget::Scroll);
    finger.down(300.0, 0);
    assert_eq!(presses(&finger.gestures.advance(at(120))).len(), 1);
    assert!(matches!(
        finger.slide(280.0, 140).as_slice(),
        [InputEvent::PointerCancel { contact: 7 }]
    ));
}

#[test]
fn a_flick_coasts_on_and_the_next_touch_stops_it_without_tapping() {
    let mut finger = Finger::over(TouchTarget::Scroll);
    finger.down(500.0, 0);
    finger.slide(480.0, 16);
    finger.slide(440.0, 32);
    finger.slide(400.0, 48);
    finger.up(400.0, 50);
    let coasted = finger.coast();
    assert!((900.0..1500.0).contains(&coasted), "{coasted}");

    finger.down(500.0, 1000);
    finger.slide(480.0, 1016);
    finger.slide(400.0, 1032);
    finger.up(400.0, 1034);
    assert!(finger.gestures.deadline().is_some());
    assert!(finger.down(300.0, 1100).is_empty());
    assert!(finger.up(300.0, 1140).is_empty());
    assert_eq!(finger.gestures.deadline(), None);
}

#[test]
fn holding_still_opens_the_context_menu_and_lifting_does_nothing_more() {
    let mut finger = Finger::over(TouchTarget::Scroll);
    finger.down(100.0, 0);
    finger.gestures.advance(at(120));
    let held = finger.gestures.advance(at(500));
    assert!(matches!(held[0], InputEvent::PointerCancel { contact: 7 }));
    assert_eq!(
        presses(&held),
        [(PointerKind::Mouse, PointerButton::Secondary)]
    );
    assert!(finger.up(100.0, 700).is_empty());
}

#[test]
fn holding_text_selects_the_word_under_the_finger() {
    let mut finger = Finger::over(TouchTarget::Text);
    finger.down(100.0, 0);
    finger.gestures.advance(at(120));
    let held = finger.gestures.advance(at(500));
    assert_eq!(
        presses(&held),
        [(PointerKind::Mouse, PointerButton::Primary); 2]
    );
    let widened = finger.slide(130.0, 600);
    assert!(
        matches!(widened[..], [InputEvent::PointerMove(pointer)] if pointer.position.y == 130.0 && pointer.buttons == 1)
    );
    assert_eq!(finger.gestures.take_edit_menu(), None);
    assert!(matches!(
        finger.up(130.0, 700)[..],
        [InputEvent::PointerUp(_, PointerButton::Primary)]
    ));
    assert_eq!(
        finger.gestures.take_edit_menu(),
        Some(Point::new(40.0, 130.0))
    );
}

#[test]
fn a_double_tap_on_text_offers_the_edit_menu_but_two_slow_taps_do_not() {
    let mut finger = Finger::over(TouchTarget::Text);
    let tap = |finger: &mut Finger, millis| {
        finger.down(100.0, millis);
        finger.up(100.0, millis + 50);
        finger.gestures.take_edit_menu()
    };
    assert_eq!(tap(&mut finger, 0), None);
    assert_eq!(tap(&mut finger, 1000), None);
    assert_eq!(tap(&mut finger, 1200), Some(Point::new(40.0, 100.0)));
}

#[test]
fn a_slider_follows_the_finger_from_the_first_point() {
    let mut finger = Finger::over(TouchTarget::Drag);
    assert_eq!(presses(&finger.down(100.0, 0)).len(), 1);
    assert!(matches!(
        finger.slide(101.0, 8).as_slice(),
        [InputEvent::PointerMove(_)]
    ));
    assert!(matches!(
        finger.up(140.0, 80).as_slice(),
        [InputEvent::PointerUp(..)]
    ));
}

#[test]
fn losing_focus_mid_press_releases_the_pressed_control() {
    let mut finger = Finger::over(TouchTarget::Scroll);
    finger.down(100.0, 0);
    finger.gestures.advance(at(120));
    assert!(matches!(
        finger.gestures.interrupt().as_slice(),
        [InputEvent::PointerCancel { contact: 7 }]
    ));
    assert!(finger.up(100.0, 300).is_empty());
}

#[test]
fn pulling_content_down_leaves_the_text_field_but_scrolling_on_keeps_typing() {
    let mut finger = Finger::over(TouchTarget::Scroll);
    finger.down(100.0, 0);
    finger.slide(60.0, 16);
    finger.up(60.0, 400);
    assert_eq!(finger.gestures.take_text_exit(), None);

    finger.down(100.0, 1000);
    finger.slide(140.0, 1016);
    assert_eq!(
        finger.gestures.take_text_exit(),
        Some(TextExit::PulledDown(Point::new(40.0, 100.0)))
    );
    finger.up(140.0, 1400);
    assert_eq!(finger.gestures.take_text_exit(), None);
}

#[test]
fn every_finger_reaches_a_surface_that_asks_for_contacts() {
    let mut gestures = TouchGestures::default();
    let touching = |contact, y| PointerEvent {
        contact,
        ..finger(y, 1)
    };
    let events = [
        InputEvent::PointerDown(touching(1, 10.0), PointerButton::Primary),
        InputEvent::PointerDown(touching(2, 90.0), PointerButton::Primary),
        InputEvent::PointerMove(touching(2, 120.0)),
        InputEvent::PointerUp(touching(1, 10.0), PointerButton::Primary),
        InputEvent::PointerMove(touching(2, 140.0)),
    ];
    for (step, event) in (0..).zip(&events) {
        let delivered = gestures.input(event, at(step * 400), |_| TouchTarget::Contacts);
        assert_eq!(delivered, [event.clone()]);
        assert_eq!(gestures.deadline(), None);
    }
    assert_eq!(
        gestures.interrupt(),
        [InputEvent::PointerCancel { contact: 2 }]
    );
}

#[test]
fn horizontal_drags_keep_the_original_press_but_vertical_swipes_scroll() {
    let mut row = Finger::over(TouchTarget::HorizontalDrag);
    assert!(row.down(100.0, 0).is_empty());
    let mut moved = finger(103.0, 1);
    moved.position.x += 80.0;
    let swipe = row
        .gestures
        .input(&InputEvent::PointerMove(moved), at(15), |_| unreachable!());
    assert!(
        matches!(swipe.as_slice(), [InputEvent::PointerDown(start,PointerButton::Primary),InputEvent::PointerMove(end)] if start.position == finger(100.0,1).position && *end==moved)
    );
    assert!(matches!(
        row.up(103.0, 30).as_slice(),
        [InputEvent::PointerUp(..)]
    ));
    assert!(row.down(100.0, 50).is_empty());
    assert!(row.slide(70.0, 80).is_empty());
    assert!(scrolled(&row.slide(50.0, 95)) > 0.0);
}

#[test]
fn pinching_cancels_rotation_and_lifting_cannot_click_the_picture() {
    let mut picture = Finger::over(TouchTarget::Transform);
    assert!(picture.down(10.0, 0).is_empty());
    assert!(matches!(
        picture.slide(30.0, 20).as_slice(),
        [InputEvent::PointerDown(..), InputEvent::PointerMove(_)]
    ));
    let second = |y| PointerEvent {
        contact: 8,
        ..finger(y, 1)
    };
    let mut send = |event| picture.gestures.input(&event, at(40), |_| unreachable!());
    assert!(matches!(
        send(InputEvent::PointerDown(
            second(50.0),
            PointerButton::Primary
        ))
        .as_slice(),
        [
            InputEvent::PointerCancel { contact: 7 },
            InputEvent::Gesture {
                phase: aqua_core::Phase::Began,
                ..
            }
        ]
    ));
    assert!(matches!(
        send(InputEvent::PointerMove(second(70.0))).as_slice(),
        [
            InputEvent::Gesture {
                gesture: aqua_core::Gesture::Magnify { ratio: 2.0 },
                ..
            },
            InputEvent::Gesture {
                gesture: aqua_core::Gesture::Swipe {
                    fingers: 2,
                    y: 10.0,
                    ..
                },
                ..
            }
        ]
    ));
    assert!(matches!(
        send(InputEvent::PointerCancel { contact: 8 }).as_slice(),
        [InputEvent::Gesture {
            phase: aqua_core::Phase::Cancelled,
            ..
        }]
    ));
    assert!(picture.up(30.0, 60).is_empty());
    assert!(picture.down(20.0, 80).is_empty());
    assert_eq!(
        presses(&picture.up(20.0, 100)),
        [(PointerKind::Touch, PointerButton::Primary)]
    );
}
