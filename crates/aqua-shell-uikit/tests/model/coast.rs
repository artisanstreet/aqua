use std::time::Duration;

use aqua_shell_uikit::model::coast::{Coast, Step};

fn settle(frame: Duration) -> (f64, u32) {
    let mut coast = Coast::from_velocity(0.0, -1000.0).expect("a flick coasts");
    let mut travelled = 0.0;
    for count in 1..10_000 {
        match coast.advance(frame * count) {
            Step::Moving { dy, .. } => travelled += dy,
            Step::Settled { dy, .. } => return (travelled + dy, count),
        }
    }
    panic!("a coast settles");
}

#[test]
fn a_flick_travels_equally_far_at_sixty_and_a_hundred_and_twenty_hertz() {
    let (slow, _) = settle(Duration::from_micros(16_667));
    let (fast, _) = settle(Duration::from_micros(8_333));
    assert!((slow - fast).abs() < 0.001, "{slow} and {fast}");
    assert!((-500.0..-480.0).contains(&slow), "{slow}");
}

#[test]
fn a_flick_slows_down_every_frame() {
    let mut coast = Coast::from_velocity(600.0, 0.0).expect("a flick coasts");
    let steps: Vec<f64> = (1..60)
        .map(
            |count| match coast.advance(Duration::from_millis(16) * count) {
                Step::Moving { dx, .. } | Step::Settled { dx, .. } => dx,
            },
        )
        .collect();
    assert!(steps.windows(2).all(|pair| pair[1] < pair[0]), "{steps:?}");
}

#[test]
fn lifting_still_fingers_does_not_coast() {
    assert_eq!(Coast::from_velocity(20.0, 20.0), None);
}
