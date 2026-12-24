use aqua_protocol::Instant;
use std::time::Duration;

pub const FRAME_GAP: Duration = Duration::from_millis(100);
pub const QUIET: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Activity {
    #[default]
    Asleep,
    Idle {
        last: Instant,
    },
    Animating {
        last: Instant,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Keep,
    Begin,
    CheckIn(Duration),
    End,
}

impl Activity {
    pub fn turned(self, now: Instant) -> (Self, Step) {
        match self {
            Self::Idle { last } if now.saturating_duration_since(last) <= FRAME_GAP => {
                (Self::Animating { last: now }, Step::Begin)
            }
            Self::Asleep | Self::Idle { .. } => (Self::Idle { last: now }, Step::Keep),
            Self::Animating { .. } => (Self::Animating { last: now }, Step::Keep),
        }
    }

    pub fn checked(self, now: Instant) -> (Self, Step) {
        match self {
            Self::Animating { last } => {
                let quiet = now.saturating_duration_since(last);
                match QUIET.checked_sub(quiet) {
                    Some(left) if !left.is_zero() => (self, Step::CheckIn(left)),
                    _ => (Self::Idle { last }, Step::End),
                }
            }
            Self::Asleep | Self::Idle { .. } => (self, Step::Keep),
        }
    }
}
