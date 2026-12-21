use aqua_core::ScrollDelta;
use aqua_motion::{MotionKind, Track};
use aqua_runtime::glide::{self, NOTCH_PIXELS};

fn lines(x: f32, y: f32) -> ScrollDelta {
    ScrollDelta::Lines { x, y }
}

#[test]
fn wheel_line_travel_is_proportional_on_both_axes() {
    use aqua_core::Point;
    assert_eq!(
        glide::notch_pixels(lines(0.0, 1.0)),
        Some(Point::new(0.0, NOTCH_PIXELS))
    );
    assert_eq!(
        glide::notch_pixels(lines(0.0, -2.0)),
        Some(Point::new(0.0, -2.0 * NOTCH_PIXELS))
    );
    assert_eq!(
        glide::notch_pixels(lines(1.0, 0.0)),
        Some(Point::new(NOTCH_PIXELS, 0.0))
    );
    assert_eq!(
        glide::notch_pixels(lines(0.0, 0.33)),
        Some(Point::new(0.0, 0.33 * NOTCH_PIXELS))
    );
    assert_eq!(
        glide::notch_pixels(lines(0.25, 1.0)),
        Some(Point::new(0.25 * NOTCH_PIXELS, NOTCH_PIXELS))
    );
    assert_eq!(glide::notch_pixels(lines(0.0, 0.0)), None);
    assert_eq!(glide::notch_pixels(lines(f32::MAX, 1.0)), None);
}

#[test]
fn precise_pixel_deltas_never_glide_even_on_the_line_grid() {
    for y in [16.0, -32.0, 48.0] {
        assert_eq!(glide::notch_pixels(ScrollDelta::Pixels { x: 0.0, y }), None);
    }
}

#[test]
fn the_glide_kind_is_a_critically_damped_spring_that_never_overshoots() {
    let MotionKind::Spring(params) = glide::kind() else {
        panic!("glide must be a spring");
    };
    let zeta = params.damping / (2.0 * params.stiffness.sqrt());
    assert!((zeta - 1.0).abs() < 1e-3);

    let mut track = Track::new(
        aqua_motion::MotionValue::Scalar(0.0),
        glide::kind(),
        aqua_motion::ReducedMotion::Full,
        0.0,
    );
    track
        .shift(
            aqua_motion::MotionValue::Scalar(200.0),
            aqua_motion::MotionValue::Scalar(0.0),
            glide::kind(),
            0.0,
        )
        .unwrap();
    let mut t = 0.0;
    let mut previous = 200.0_f32;
    while !track.is_settled() && t < 3.0 {
        t += 1.0 / 240.0;
        let aqua_motion::MotionValue::Scalar(value) = track.sample(t) else {
            unreachable!();
        };
        assert!(
            (0.0..=previous + 1e-4).contains(&value),
            "{value} after {previous}"
        );
        previous = value;
    }
    assert!(track.is_settled());
    assert!(t < 1.0, "settles within a second, took {t}");
}
