use std::time::{Duration, Instant};

use crate::hal::selection::{AdapterId, LostAdapter};

pub const REPEATED_LOSSES: usize = 3;
pub const LOSS_SPAN: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Retry,
    Exclude,
}

#[derive(Clone, Debug, Default)]
pub struct Losses {
    recent: Vec<(AdapterId, Instant)>,
    excluded: Vec<LostAdapter>,
}

impl Losses {
    pub fn record(&mut self, id: AdapterId, name: &str, at: Instant) -> Verdict {
        self.recent
            .retain(|(_, when)| at.saturating_duration_since(*when) < LOSS_SPAN);
        self.recent.push((id, at));
        let repeated = self
            .recent
            .iter()
            .filter(|(adapter, _)| *adapter == id)
            .count()
            >= REPEATED_LOSSES;
        match repeated && !self.excluded.iter().any(|lost| lost.id == id) {
            true => {
                self.excluded.push(LostAdapter {
                    id,
                    name: name.to_owned(),
                });
                Verdict::Exclude
            }
            false => Verdict::Retry,
        }
    }

    pub fn excluded(&self) -> &[LostAdapter] {
        &self.excluded
    }
}
