use aqua_core::{Gesture, Phase, Point, ScrollPhase};
use aqua_shell_win32::manipulation::*;

enum Step {
    Status(Status),
    Moved(f32, f32, f32),
}

fn play(steps: impl IntoIterator<Item = Step>) -> Vec<Motion> {
    let mut manipulation = Manipulation::default();
    let motions = steps
        .into_iter()
        .flat_map(|step| match step {
            Step::Status(status) => manipulation.status(status).into_iter().collect(),
            Step::Moved(scale, x, y) => manipulation.moved(Transform { scale, x, y }),
        })
        .collect();
    assert!(!manipulation.is_moving(), "every script ends settled");
    motions
}

fn scroll(x: f32, y: f32, phase: ScrollPhase) -> Motion {
    Motion::Scroll {
        by: Point::new(x, y),
        phase,
    }
}

fn magnify(ratio: f32, phase: Phase) -> Motion {
    Motion::Gesture {
        gesture: Gesture::Magnify { ratio },
        phase,
    }
}

#[test]
fn a_swipe_scrolls_against_the_content_and_then_coasts() {
    let motions = play([
        Step::Status(Status::Touched),
        Step::Moved(1.0, 0.0, 0.0),
        Step::Moved(1.0, 0.0, -12.0),
        Step::Moved(1.0, 0.0, -30.0),
        Step::Status(Status::Coasting),
        Step::Moved(1.0, 0.0, -40.0),
        Step::Moved(1.0, 0.0, -45.0),
        Step::Status(Status::Settled),
        Step::Moved(1.0, 0.0, 0.0),
    ]);
    assert_eq!(
        motions,
        vec![
            scroll(0.0, 12.0, ScrollPhase::Contact(Phase::Began)),
            scroll(0.0, 18.0, ScrollPhase::Contact(Phase::Changed)),
            scroll(0.0, 0.0, ScrollPhase::Contact(Phase::Ended)),
            scroll(0.0, 10.0, ScrollPhase::Momentum(Phase::Began)),
            scroll(0.0, 5.0, ScrollPhase::Momentum(Phase::Changed)),
            scroll(0.0, 0.0, ScrollPhase::Momentum(Phase::Ended)),
        ]
    );
}

#[test]
fn a_pinch_magnifies_by_steps_and_never_scrolls() {
    let motions = play([
        Step::Status(Status::Touched),
        Step::Moved(1.25, -125.0, -125.0),
        Step::Moved(1.25, -130.0, -125.0),
        Step::Moved(2.5, -500.0, -500.0),
        Step::Status(Status::Coasting),
        Step::Moved(2.5, -520.0, -500.0),
        Step::Status(Status::Settled),
    ]);
    assert_eq!(
        motions,
        vec![
            magnify(1.25, Phase::Began),
            magnify(2.0, Phase::Changed),
            magnify(1.0, Phase::Ended),
        ]
    );
}

#[test]
fn a_scroll_that_turns_into_a_pinch_ends_before_the_pinch_begins() {
    let motions = play([
        Step::Status(Status::Touched),
        Step::Moved(1.0, 4.0, 0.0),
        Step::Moved(0.5, 250.0, 250.0),
        Step::Status(Status::Settled),
    ]);
    assert_eq!(
        motions,
        vec![
            scroll(-4.0, 0.0, ScrollPhase::Contact(Phase::Began)),
            scroll(0.0, 0.0, ScrollPhase::Contact(Phase::Ended)),
            magnify(0.5, Phase::Began),
            magnify(1.0, Phase::Ended),
        ]
    );
}

#[test]
fn touching_while_the_content_coasts_ends_the_momentum() {
    let motions = play([
        Step::Status(Status::Touched),
        Step::Moved(1.0, 0.0, -8.0),
        Step::Status(Status::Coasting),
        Step::Moved(1.0, 0.0, -16.0),
        Step::Status(Status::Touched),
        Step::Status(Status::Settled),
    ]);
    assert_eq!(
        motions[3..],
        [scroll(0.0, 0.0, ScrollPhase::Momentum(Phase::Ended))]
    );
}
