use std::time::Duration;

const DECAY_PER_SECOND: f64 = 2.002_002_670_673_4;
const SLOWEST_START: f64 = 50.0;
const SLOWEST_COAST: f64 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Moving { dx: f64, dy: f64 },
    Settled { dx: f64, dy: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Coast {
    velocity: (f64, f64),
    lasts: f64,
    covered: f64,
}

impl Coast {
    #[must_use]
    pub fn from_velocity(x: f64, y: f64) -> Option<Self> {
        let speed = x.hypot(y);
        (speed.is_finite() && speed >= SLOWEST_START).then(|| Self {
            velocity: (x, y),
            lasts: (speed / SLOWEST_COAST).ln() / DECAY_PER_SECOND,
            covered: 0.0,
        })
    }

    pub fn advance(&mut self, elapsed: Duration) -> Step {
        let at = elapsed.as_secs_f64().min(self.lasts);
        let covered = -(-DECAY_PER_SECOND * at).exp_m1() / DECAY_PER_SECOND;
        let step = covered - std::mem::replace(&mut self.covered, covered);
        let (dx, dy) = (self.velocity.0 * step, self.velocity.1 * step);
        match at < self.lasts {
            true => Step::Moving { dx, dy },
            false => Step::Settled { dx, dy },
        }
    }
}
