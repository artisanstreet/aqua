pub use aqua_ui::collection::{fr, Column, ColumnBuilder, ColumnWidth, List, Table};

use aqua_ui::motion::{Easing, Motion, MotionRef, MotionTheme, MotionToken, SpringParams};

#[derive(Clone, Copy, Debug, Default)]
pub struct MotionKit;

impl MotionKit {
    pub const INSTANT: Motion = Motion::INSTANT;

    #[must_use]
    pub const fn spring(self, params: SpringParams) -> Motion {
        Motion::spring(params)
    }

    #[must_use]
    pub const fn tween(self, duration_secs: f64, easing: Easing) -> Motion {
        Motion::tween(duration_secs, easing)
    }

    #[must_use]
    pub const fn token(self, name: &'static str) -> MotionToken {
        MotionToken::new(name)
    }

    #[must_use]
    pub fn theme(self, fallback: Motion) -> MotionTheme {
        MotionTheme::new(fallback)
    }

    #[must_use]
    pub fn reference(self, motion: impl Into<MotionRef>) -> MotionRef {
        motion.into()
    }
}
