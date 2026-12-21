use super::{Focus, Part, Signal, Track};
use aqua_core::{Gesture, Phase};
use aqua_protocol::WindowId;

fn focus() -> Option<Focus> {
    Some(Focus {
        window: WindowId::new(1).unwrap(),
        part: Part::Content,
        serial: 1,
        at: (10.0, 20.0),
    })
}

fn play(focus: Option<Focus>, signals: &[Signal]) -> (Track, Vec<(Phase, Gesture)>) {
    signals
        .iter()
        .fold((Track::Idle, Vec::new()), |(track, mut seen), signal| {
            let (track, events) = track.advance(focus, *signal);
            seen.extend(events);
            (track, seen)
        })
}

#[test]
fn a_pinch_reports_each_step_relative_to_the_one_before() {
    let moved = |scale, clockwise_degrees| Signal::PinchMoved {
        scale,
        clockwise_degrees,
    };
    let (track, seen) = play(
        focus(),
        &[
            Signal::PinchBegan,
            moved(1.5, 0.0),
            moved(3.0, 180.0),
            Signal::Ended,
        ],
    );
    let magnify = |ratio| Gesture::Magnify { ratio };
    let rotate = |clockwise_radians| Gesture::Rotate { clockwise_radians };
    assert_eq!(track, Track::Idle);
    assert_eq!(
        seen,
        vec![
            (Phase::Began, magnify(1.0)),
            (Phase::Began, rotate(0.0)),
            (Phase::Changed, magnify(1.5)),
            (Phase::Changed, magnify(2.0)),
            (Phase::Changed, rotate(std::f32::consts::PI)),
            (Phase::Ended, magnify(1.0)),
            (Phase::Ended, rotate(0.0)),
        ]
    );
}

#[test]
fn a_swipe_keeps_its_finger_count_and_reports_being_cancelled() {
    let (_, seen) = play(
        focus(),
        &[
            Signal::SwipeBegan { fingers: 3 },
            Signal::SwipeMoved { x: 12.0, y: -4.0 },
            Signal::Cancelled,
        ],
    );
    let swipe = |x, y| Gesture::Swipe { fingers: 3, x, y };
    assert_eq!(
        seen,
        vec![
            (Phase::Began, swipe(0.0, 0.0)),
            (Phase::Changed, swipe(12.0, -4.0)),
            (Phase::Cancelled, swipe(0.0, 0.0)),
        ]
    );
}

#[test]
fn a_gesture_that_starts_outside_the_content_stays_silent() {
    let (_, seen) = play(
        None,
        &[
            Signal::SwipeBegan { fingers: 4 },
            Signal::SwipeMoved { x: 1.0, y: 1.0 },
            Signal::Ended,
        ],
    );
    assert_eq!(seen, Vec::new());
}
