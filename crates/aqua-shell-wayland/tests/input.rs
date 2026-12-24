#![cfg(target_os = "linux")]

mod support;

use aqua_core::{
    InputEvent, Phase, Point, PointerButton, PointerDetail, PointerEvent, PointerKind, ScrollDelta,
    ScrollPhase,
};
use aqua_shell_wayland::testing::VirtualPointer;
use aqua_shell_wayland::Window;
use std::time::Duration;
use support::{drive, floating, inputs, options, ready, Flow};

#[test]
fn a_virtual_click_arrives_as_pointer_down_and_up_at_the_logical_position() {
    let Some(compositor) = support::compositor() else {
        return;
    };
    floating(&compositor, "com.aqua.test.click");
    let pointer = VirtualPointer::new(&compositor).unwrap();
    let window = Window::create(&options("com.aqua.test.click", (400.0, 300.0))).unwrap();
    let probe = compositor.clone();
    let mut phase = 0;
    let log = drive(&[window], Duration::from_secs(5), move |context| {
        let up = context.saw(|event| {
            matches!(
                event,
                aqua_shell::ShellEvent::Input(InputEvent::PointerUp(..))
            )
        });
        let entered = context.saw(|event| *event == aqua_shell::ShellEvent::PointerEntered);
        match (up, phase, entered, ready(&probe, "com.aqua.test.click")) {
            (true, _, _, _) => return Flow::Done,
            (false, 0, _, Some(rect)) => {
                phase = 1;
                pointer
                    .move_to((rect.x + 100) as u32, (rect.y + 50) as u32)
                    .unwrap();
            }
            (false, 1, true, _) => {
                phase = 2;
                pointer.press(VirtualPointer::LEFT).unwrap();
                pointer.release(VirtualPointer::LEFT).unwrap();
            }
            _ => {}
        }
        Flow::Wait(Duration::from_millis(20))
    });
    let at = Point::new(100.0, 50.0);
    let event = |buttons| PointerEvent {
        contact: 0,
        kind: PointerKind::Mouse,
        position: at,
        buttons,
        detail: PointerDetail::NOT_REPORTED,
    };
    let presses: Vec<InputEvent> = inputs(&log)
        .into_iter()
        .filter(|input| {
            matches!(
                input,
                InputEvent::PointerDown(..) | InputEvent::PointerUp(..)
            )
        })
        .collect();
    assert_eq!(
        presses,
        vec![
            InputEvent::PointerDown(event(1), PointerButton::Primary),
            InputEvent::PointerUp(event(0), PointerButton::Primary),
        ]
    );
}

#[test]
fn one_wheel_notch_scrolls_the_same_distance_as_on_windows() {
    let Some(compositor) = support::compositor() else {
        return;
    };
    floating(&compositor, "com.aqua.test.wheel");
    let pointer = VirtualPointer::new(&compositor).unwrap();
    let window = Window::create(&options("com.aqua.test.wheel", (400.0, 300.0))).unwrap();
    let probe = compositor.clone();
    let mut phase = 0;
    let log = drive(&[window], Duration::from_secs(5), move |context| {
        let seen = context.saw(|event| {
            matches!(
                event,
                aqua_shell::ShellEvent::Input(InputEvent::Scroll { .. })
            )
        });
        let entered = context.saw(|event| *event == aqua_shell::ShellEvent::PointerEntered);
        match (seen, phase, entered, ready(&probe, "com.aqua.test.wheel")) {
            (true, _, _, _) => return Flow::Done,
            (false, 0, _, Some(rect)) => {
                phase = 1;
                pointer
                    .move_to((rect.x + 200) as u32, (rect.y + 150) as u32)
                    .unwrap();
            }
            (false, 1, true, _) => {
                phase = 2;
                pointer.wheel(true, 1).unwrap();
            }
            _ => {}
        }
        Flow::Wait(Duration::from_millis(20))
    });
    let scrolls: Vec<InputEvent> = inputs(&log)
        .into_iter()
        .filter(|input| matches!(input, InputEvent::Scroll { .. }))
        .collect();
    let windows_notch_down = aqua_shell::input::scroll(true, -120);
    assert_eq!(
        scrolls,
        vec![InputEvent::Scroll {
            at: Point::new(200.0, 150.0),
            delta: windows_notch_down,
            phase: aqua_core::ScrollPhase::NotReported,
            source: aqua_core::ScrollSource::Wheel,
        }]
    );
    assert_eq!(windows_notch_down.logical().y, 16.0);
}

#[test]
fn a_touchpad_scroll_reports_when_the_fingers_land_move_and_lift() {
    let Some(compositor) = support::compositor() else {
        return;
    };
    let app = "com.aqua.test.fingers";
    floating(&compositor, app);
    let pointer = VirtualPointer::new(&compositor).unwrap();
    let window = Window::create(&options(app, (400.0, 300.0))).unwrap();
    let probe = compositor.clone();
    let mut phase = 0;
    let log = drive(&[window], Duration::from_secs(5), move |context| {
        let entered = context.saw(|event| *event == aqua_shell::ShellEvent::PointerEntered);
        let ended = context.saw(|event| {
            matches!(
                event,
                aqua_shell::ShellEvent::Input(InputEvent::Scroll {
                    phase: ScrollPhase::Contact(Phase::Ended),
                    ..
                })
            )
        });
        match (phase, entered, ended, ready(&probe, app)) {
            (_, _, true, _) => return Flow::Done,
            (0, _, _, Some(rect)) => {
                phase = 1;
                pointer
                    .move_to((rect.x + 200) as u32, (rect.y + 150) as u32)
                    .unwrap();
            }
            (1, true, ..) => {
                phase = 2;
                pointer.fingers(0.0, 6.0).unwrap();
                pointer.fingers(2.0, 9.0).unwrap();
                pointer.lift_fingers().unwrap();
            }
            _ => {}
        }
        Flow::Wait(Duration::from_millis(20))
    });
    let scrolls: Vec<(ScrollDelta, ScrollPhase)> = inputs(&log)
        .into_iter()
        .filter_map(|input| match input {
            InputEvent::Scroll { delta, phase, .. } => Some((delta, phase)),
            _ => None,
        })
        .collect();
    let pixels = |x, y| ScrollDelta::Pixels { x, y };
    assert_eq!(
        scrolls,
        vec![
            (pixels(0.0, 6.0), ScrollPhase::Contact(Phase::Began)),
            (pixels(2.0, 9.0), ScrollPhase::Contact(Phase::Changed)),
            (pixels(0.0, 0.0), ScrollPhase::Contact(Phase::Ended)),
        ]
    );
}
