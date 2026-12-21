use aqua_core::{Point, ScrollDelta};
use aqua_motion::{Easing, MotionKind, SpringParams};

pub const NOTCH_PIXELS: f32 = ScrollDelta::NOTCH_PIXELS;
pub const GLIDE_SECS: f32 = 0.25;

fn notches(lines: f32) -> Option<f32> {
    match lines == 0.0 {
        true => Some(0.0),
        false => (lines.is_finite() && lines.abs() >= 1.0 && lines.fract() == 0.0)
            .then_some(lines * NOTCH_PIXELS),
    }
}

#[must_use]
pub fn notch_pixels(delta: ScrollDelta) -> Option<Point> {
    let ScrollDelta::Lines { x, y } = delta else {
        return None;
    };
    let (x, y) = (notches(x)?, notches(y)?);
    (x != 0.0 || y != 0.0).then_some(Point::new(x, y))
}

#[must_use]
pub fn kind() -> MotionKind {
    MotionKind::Spring(SpringParams::from_duration_bounce(GLIDE_SECS, 0.0))
}

#[must_use]
pub fn fling_kind() -> MotionKind {
    MotionKind::Tween {
        duration_secs: aqua_ui::scroll_gesture::FLING_SECS,
        easing: Easing::SmoothOut,
    }
}
