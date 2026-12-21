use aqua_core::ScrollDelta;
use aqua_motion::{MotionKind, SpringParams};

pub const NOTCH_PIXELS: f32 = ScrollDelta::NOTCH_PIXELS;
pub const GLIDE_SECS: f32 = 0.25;

#[must_use]
pub fn notch_pixels(delta: ScrollDelta) -> Option<f32> {
    match delta {
        ScrollDelta::Lines { x, y: lines }
            if x == 0.0 && lines.is_finite() && lines.abs() >= 1.0 && lines.fract() == 0.0 =>
        {
            Some(lines * NOTCH_PIXELS)
        }
        ScrollDelta::Lines { .. } | ScrollDelta::Pixels { .. } => None,
    }
}

#[must_use]
pub fn kind() -> MotionKind {
    MotionKind::Spring(SpringParams::from_duration_bounce(GLIDE_SECS, 0.0))
}
