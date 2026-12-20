use std::time::{Duration, Instant};

pub const REPEATED_LOSSES: usize = 3;
pub const LOSS_SPAN: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Retry,
    Exclude,
}

#[derive(Clone, Debug, Default)]
pub struct Losses {
    recent: Vec<(String, Instant)>,
    excluded: Vec<String>,
}

impl Losses {
    pub fn record(&mut self, adapter: &str, at: Instant) -> Verdict {
        self.recent
            .retain(|(_, when)| at.saturating_duration_since(*when) < LOSS_SPAN);
        self.recent.push((adapter.to_owned(), at));
        let repeated = self
            .recent
            .iter()
            .filter(|(name, _)| name == adapter)
            .count()
            >= REPEATED_LOSSES;
        match repeated && !self.excluded.iter().any(|name| name == adapter) {
            true => {
                self.excluded.push(adapter.to_owned());
                Verdict::Exclude
            }
            false => Verdict::Retry,
        }
    }

    pub fn excluded(&self) -> &[String] {
        &self.excluded
    }
}
