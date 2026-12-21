use super::{Action, Change, Pen, Press, Step, Target};
use crate::input::pointer::Part;
use aqua_core::{PointerDetail, PointerKind, Pressure, Reading, Tilt};
use aqua_protocol::WindowId;

const TARGET: fn() -> Target = || Target {
    window: WindowId::new(1).unwrap(),
    part: Part::Content,
    serial: 7,
};

fn frame(pen: &mut Pen, changes: &[Change]) -> Vec<Action> {
    changes.iter().for_each(|change| pen.note(*change));
    pen.frame()
        .into_iter()
        .map(|Step { action, .. }| action)
        .collect()
}

#[test]
fn a_stroke_carries_pressure_and_tilt_in_every_event() {
    let mut pen = Pen::new(9);
    let entered = frame(
        &mut pen,
        &[
            Change::Near(TARGET()),
            Change::At(10.0, 20.0),
            Change::Tilt(30.0, -45.0),
        ],
    );
    assert!(matches!(entered[..], [Action::Entered, Action::Moved(_)]));
    let pressed = frame(
        &mut pen,
        &[
            Change::Down {
                press: Press::Tip,
                serial: 8,
            },
            Change::Pressure(65535),
        ],
    );
    let [Action::Moved(_), Action::Down { event, .. }] = pressed[..] else {
        panic!("the press follows its pressure: {pressed:?}");
    };
    assert_eq!((event.kind, event.contact), (PointerKind::Pen, 9));
    assert_eq!((event.position.x, event.position.y), (10.0, 20.0));
    assert_eq!(event.buttons, 1);
    assert_eq!(
        event.detail,
        PointerDetail {
            pressure: Reading::from(Pressure::new(1.0)),
            tilt: Reading::from(Tilt::new(30.0, -45.0)),
            ..PointerDetail::NOT_REPORTED
        }
    );
}

#[test]
fn a_pen_pulled_away_mid_stroke_leaves_pressed_and_starts_clean() {
    let mut pen = Pen::new(9);
    frame(&mut pen, &[Change::Near(TARGET()), Change::At(1.0, 1.0)]);
    frame(
        &mut pen,
        &[Change::Down {
            press: Press::Tip,
            serial: 8,
        }],
    );
    assert_eq!(
        frame(&mut pen, &[Change::Away]),
        vec![Action::Left { pressed: true }]
    );
    assert_eq!(
        frame(&mut pen, &[Change::At(5.0, 5.0)]),
        Vec::new(),
        "nothing is reported while the pen is away"
    );
    let returned = frame(&mut pen, &[Change::Near(TARGET()), Change::At(2.0, 2.0)]);
    let [Action::Entered, Action::Moved(event)] = returned[..] else {
        panic!("the pen enters again: {returned:?}");
    };
    assert_eq!(event.buttons, 0);
}
