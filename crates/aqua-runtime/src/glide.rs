use aqua_core::{Point, ScrollDelta};
use aqua_motion::{Easing, MotionKind, SpringParams};

pub const NOTCH_PIXELS: f32 = ScrollDelta::NOTCH_PIXELS;
pub const GLIDE_SECS: f32 = 0.25;

#[must_use]
pub fn notch_pixels(delta: ScrollDelta) -> Option<Point> {
    let ScrollDelta::Lines { x, y } = delta else {
        return None;
    };
    let pixels = Point::new(x * NOTCH_PIXELS, y * NOTCH_PIXELS);
    (pixels != Point::ZERO && pixels.x.is_finite() && pixels.y.is_finite()).then_some(pixels)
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
