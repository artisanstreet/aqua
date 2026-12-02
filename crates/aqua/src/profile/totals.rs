use std::collections::HashMap;

use aqua_protocol::probe::Metric;

use super::recorder::Role;

pub(crate) const METRICS: usize = Metric::ALL.len();

#[derive(Clone, Debug)]
pub struct FrameTotals([Option<u64>; METRICS]);

impl Default for FrameTotals {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameTotals {
    #[must_use]
    pub const fn new() -> Self {
        Self([None; METRICS])
    }

    pub fn add(&mut self, metric: Metric, value: u64) {
        let total = &mut self.0[metric.index()];
        *total = Some(total.unwrap_or(0).saturating_add(value));
    }

    pub fn absorb(&mut self, other: &FrameTotals) {
        Metric::ALL
            .into_iter()
            .zip(other.0)
            .filter_map(|(metric, total)| total.map(|total| (metric, total)))
            .for_each(|(metric, total)| self.add(metric, total));
    }

    pub fn finish(&mut self) -> impl Iterator<Item = (Metric, u64)> {
        let quiet = self.0.map(|total| total.map(|_| 0));
        let finished = std::mem::replace(&mut self.0, quiet);
        Metric::ALL
            .into_iter()
            .zip(finished)
            .filter_map(|(metric, total)| total.map(|total| (metric, total)))
    }
}

#[derive(Debug)]
struct Open {
    key: FrameKey,
    totals: FrameTotals,
    framed: bool,
}

pub type FrameKey = (Role, u64);

#[derive(Debug, Default)]
pub struct Ledger {
    open: Vec<Open>,
    carried: HashMap<FrameKey, FrameTotals>,
}

impl Ledger {
    pub fn begin(&mut self, role: Role, window: u64) {
        self.open.push(Open {
            key: (role, window),
            totals: FrameTotals::new(),
            framed: false,
        });
    }

    pub fn add(&mut self, metric: Metric, value: u64) {
        if let Some(open) = self.open.last_mut() {
            open.totals.add(metric, value);
        }
    }

    pub fn framed(&mut self) {
        if let Some(open) = self.open.last_mut() {
            open.framed = true;
        }
    }

    pub fn end(&mut self, role: Role) -> Option<(FrameKey, Vec<(Metric, u64)>)> {
        let open = self.open.pop_if(|open| open.key.0 == role)?;
        let carried = self.carried.entry(open.key).or_default();
        carried.absorb(&open.totals);
        open.framed
            .then(|| (open.key, carried.finish().collect()))
    }

    pub fn discard(&mut self) {
        self.open.clear();
        self.carried.clear();
    }
}
