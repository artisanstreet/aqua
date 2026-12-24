use std::time::Duration;

use aqua_protocol::Instant;

const TRIM_INTERVAL_FRAMES: u64 = 300;
const UNUSED_FRAMES: u64 = 600;
pub const IDLE_TRIM_AFTER: Duration = Duration::from_secs(2);
pub const VISIBLE_IDLE_TRIM_AFTER: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrimInput {
    pub now: Instant,
    pub uploaded: bool,
    pub cpu_time: Duration,
    pub gpu_time: Option<Duration>,
    pub budget: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrimAction {
    Keep,
    Unused(u64),
}

#[derive(Clone, Copy, Debug)]
enum Holdings {
    Active { last_frame: Instant },
    Trimmed,
}

#[derive(Clone, Copy, Debug)]
pub struct TrimPolicy {
    since_trim: u64,
    holdings: Holdings,
}

impl Default for TrimPolicy {
    fn default() -> Self {
        Self {
            since_trim: 0,
            holdings: Holdings::Trimmed,
        }
    }
}

impl TrimPolicy {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn idle_deadline(&self, after: Duration) -> Option<Instant> {
        match self.holdings {
            Holdings::Active { last_frame } => Some(last_frame + after),
            Holdings::Trimmed => None,
        }
    }

    pub fn trimmed(&mut self) {
        *self = Self::default();
    }

    pub fn presented(&mut self, input: TrimInput) -> TrimAction {
        self.holdings = Holdings::Active {
            last_frame: input.now,
        };
        self.since_trim += 1;
        let cost = input
            .gpu_time
            .map_or(input.cpu_time, |gpu| gpu.max(input.cpu_time));
        let slack = cost * 2 <= input.budget;
        match (
            self.since_trim >= TRIM_INTERVAL_FRAMES,
            input.uploaded,
            slack,
        ) {
            (true, false, true) => {
                self.since_trim = 0;
                TrimAction::Unused(UNUSED_FRAMES)
            }
            _ => TrimAction::Keep,
        }
    }
}
