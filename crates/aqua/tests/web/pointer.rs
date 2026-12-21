use aqua_core::{
    ContactSize, Phase, Point, PointerDetail, PointerKind, Pressure, Reading, ScrollDelta,
    TangentialPressure, Tilt, Twist,
};

#[path = "../../src/web/pointer.rs"]
#[allow(dead_code)]
mod pointer;

use pointer::{pointer_detail, wheel_delta, BrowserPointer, WheelAction, WheelGestures, WheelUnit};

fn raw(kind: PointerKind) -> BrowserPointer {
    BrowserPointer {
        kind,
        pressure: 0.5,
        tangential_pressure: -0.25,
        tilt_x: 30,
        tilt_y: -10,
        twist: 370,
        width: 24,
        height: 18,
    }
}

#[test]
fn pen_and_touch_report_what_they_measure_and_a_mouse_reports_nothing() {
    assert_eq!(
        pointer_detail(raw(PointerKind::Mouse)),
        PointerDetail::NOT_REPORTED
    );
    assert_eq!(
        pointer_detail(raw(PointerKind::Pen)),
        PointerDetail {
            pressure: Reading::from(Pressure::new(0.5)),
            tangential_pressure: Reading::from(TangentialPressure::new(-0.25)),
            tilt: Reading::from(Tilt::new(30.0, -10.0)),
            twist: Reading::from(Twist::new(10.0)),
            contact_size: Reading::NotReported,
        }
    );
    assert_eq!(
        pointer_detail(raw(PointerKind::Touch)),
        PointerDetail {
            pressure: Reading::from(Pressure::new(0.5)),
            contact_size: Reading::from(ContactSize::new(24.0, 18.0)),
            ..PointerDetail::NOT_REPORTED
        }
    );
}

#[test]
fn page_wheel_scrolls_most_of_the_visible_height_and_lines_stay_lines() {
    assert_eq!(
        wheel_delta(WheelUnit::of(2), 0.0, 1.0, (400.0, 800.0)),
        ScrollDelta::Pixels { x: 0.0, y: 700.0 }
    );
    assert_eq!(
        wheel_delta(WheelUnit::of(1), 0.0, 3.0, (400.0, 800.0)),
        ScrollDelta::Lines { x: 0.0, y: 3.0 }
    );
    assert_eq!(
        wheel_delta(WheelUnit::of(0), 2.0, -5.0, (400.0, 800.0)),
        ScrollDelta::Pixels { x: 2.0, y: -5.0 }
    );
}

#[test]
fn control_wheel_becomes_one_pinch_that_ends_when_scrolling_resumes_or_pauses() {
    let mut gestures = WheelGestures::default();
    let at = Point::new(10.0, 20.0);
    let zoom_in = ScrollDelta::Pixels { x: 0.0, y: -10.0 };
    assert_eq!(
        gestures.remaining_ms(|| panic!("an idle wheel should not read the clock")),
        None
    );
    let first = gestures.wheel(zoom_in, true, at, 1000.0);
    assert_eq!(first.ended, None);
    assert!(first.action.blocks_default(false, true));
    assert!(!first.action.blocks_default(false, false));
    assert!(first.action.blocks_default(true, false));
    match first.action {
        WheelAction::Magnify { phase, ratio } => {
            assert_eq!(phase, Phase::Began);
            assert!(ratio > 1.0 && ratio < 1.2);
        }
        WheelAction::Scroll(_) => panic!("control wheel scrolled"),
    }
    let second = gestures.wheel(zoom_in, true, Point::new(12.0, 20.0), 1016.0);
    assert!(matches!(
        second.action,
        WheelAction::Magnify {
            phase: Phase::Changed,
            ..
        }
    ));
    assert_eq!(gestures.remaining_ms(|| 1020.0), Some(246.0));
    let scroll = ScrollDelta::Pixels { x: 0.0, y: 40.0 };
    let resumed = gestures.wheel(scroll, false, at, 1030.0);
    assert_eq!(resumed.ended, Some(Point::new(12.0, 20.0)));
    assert_eq!(resumed.action, WheelAction::Scroll(scroll));
    assert!(!resumed.action.blocks_default(false, true));
    assert!(resumed.action.blocks_default(true, true));
    assert_eq!(gestures.wheel(scroll, false, at, 1040.0).ended, None);

    gestures.wheel(zoom_in, true, at, 2000.0);
    assert_eq!(gestures.remaining_ms(|| 2249.0), Some(1.0));
    assert_eq!(gestures.remaining_ms(|| 2250.0), Some(0.0));
    let later = gestures.wheel(zoom_in, true, at, 2250.0);
    assert_eq!(later.ended, Some(at));
    assert!(matches!(
        later.action,
        WheelAction::Magnify {
            phase: Phase::Began,
            ..
        }
    ));
    assert_eq!(gestures.end(), Some(at));
    assert_eq!(gestures.remaining_ms(|| 2251.0), None);
    assert_eq!(gestures.end(), None);
}
