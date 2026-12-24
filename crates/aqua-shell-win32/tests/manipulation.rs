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

fn rotate(clockwise_radians: f32, phase: Phase) -> Motion {
    Motion::Gesture {
        gesture: Gesture::Rotate { clockwise_radians },
        phase,
    }
}

#[test]
fn twisting_during_a_pan_stops_the_scroll_and_can_also_scale() {
    let mut interaction = Interaction::default();
    let frame = |scale, y| Transform { scale, x: 0.0, y };
    assert!(interaction.status(Status::Touched).is_empty());
    assert_eq!(
        interaction.moved(frame(1.0, -10.0), 0.0001),
        [scroll(0.0, 10.0, ScrollPhase::Contact(Phase::Began))]
    );
    assert_eq!(
        interaction.moved(frame(1.0, -13.0), -0.25),
        [
            scroll(0.0, 0.0, ScrollPhase::Contact(Phase::Ended)),
            rotate(-0.25, Phase::Began)
        ]
    );
    assert_eq!(
        interaction.moved(frame(1.25, -20.0), -0.375),
        [magnify(1.25, Phase::Began), rotate(-0.125, Phase::Changed)]
    );
    assert_eq!(
        interaction.moved(frame(2.5, -30.0), -0.25),
        [magnify(2.0, Phase::Changed), rotate(0.125, Phase::Changed)]
    );
    assert_eq!(
        interaction.status(Status::Coasting),
        [magnify(1.0, Phase::Ended), rotate(0.0, Phase::Ended)]
    );
    assert!(interaction.moved(frame(2.5, -40.0), 0.0).is_empty());
    assert!(interaction.status(Status::Settled).is_empty());
}

#[test]
fn interrupting_inertia_resets_the_origin_for_the_next_gesture() {
    let mut interaction = Interaction::default();
    let pan = |x| Transform {
        x,
        ..Transform::IDENTITY
    };
    interaction.status(Status::Touched);
    interaction.moved(pan(200.0), 0.0);
    interaction.status(Status::Coasting);
    assert_eq!(
        interaction.moved(pan(205.0), 0.0),
        [scroll(-5.0, 0.0, ScrollPhase::Momentum(Phase::Began))]
    );
    assert_eq!(
        interaction.status(Status::Touched),
        [scroll(0.0, 0.0, ScrollPhase::Momentum(Phase::Ended))]
    );
    assert_eq!(
        interaction.moved(pan(-2.0), 0.0),
        [scroll(2.0, 0.0, ScrollPhase::Contact(Phase::Began))]
    );
    assert_eq!(
        interaction.cancel(),
        [scroll(0.0, 0.0, ScrollPhase::Contact(Phase::Cancelled))]
    );
    assert!(interaction.cancel().is_empty());
}

#[test]
fn a_cancelled_twist_does_not_leak_into_the_next_contact() {
    let mut interaction = Interaction::default();
    interaction.status(Status::Touched);
    interaction.moved(Transform::IDENTITY, 0.25);
    assert_eq!(interaction.cancel(), [rotate(0.0, Phase::Cancelled)]);
    interaction.status(Status::Touched);
    assert_eq!(
        interaction.moved(Transform::IDENTITY, 0.375),
        [rotate(0.375, Phase::Began)]
    );
    assert_eq!(
        interaction.status(Status::Settled),
        [rotate(0.0, Phase::Ended)]
    );
}

#[test]
fn small_scaling_steps_accumulate_even_while_the_centroid_drifts() {
    let mut interaction = Manipulation::default();
    interaction.status(Status::Touched);
    let magnification = |scale, x| Transform { scale, x, y: 0.0 };
    interaction.moved(magnification(1.0005, 1.0));
    assert_eq!(
        interaction.moved(magnification(1.0012, 2.0)),
        [
            scroll(0.0, 0.0, ScrollPhase::Contact(Phase::Ended)),
            magnify(1.0012, Phase::Began)
        ]
    );
    assert_eq!(
        interaction.status(Status::Settled),
        Some(magnify(1.0, Phase::Ended))
    );
}
