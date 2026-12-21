use std::collections::HashMap;
use std::hash::Hash;

use crate::curve::Seconds;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cycle {
    Pulse { period: Seconds, floor: f32 },
    Sweep { delay: Seconds, duration: Seconds },
    Turn { period: Seconds },
}

impl Cycle {
    #[must_use]
    pub fn moves(self) -> bool {
        let lasting = |span: Seconds| span.is_finite() && span > 0.0;
        match self {
            Cycle::Pulse { period, floor } => lasting(period) && floor.clamp(0.0, 1.0) < 1.0,
            Cycle::Sweep { duration, .. } => lasting(duration),
            Cycle::Turn { period } => lasting(period),
        }
    }

    #[must_use]
    pub fn value(self, elapsed: Seconds) -> f32 {
        let elapsed = elapsed.max(0.0);
        match self {
            Cycle::Pulse { period, floor } => match period > 0.0 {
                true => {
                    let progress = (elapsed % period) / period;
                    let swing = (progress as f32 * std::f32::consts::TAU).cos() * 0.5 + 0.5;
                    let floor = floor.clamp(0.0, 1.0);
                    floor + (1.0 - floor) * swing
                }
                false => 1.0,
            },
            Cycle::Sweep { delay, duration } => match duration > 0.0 {
                true => {
                    let delay = delay.max(0.0);
                    let at = elapsed % (delay + duration);
                    match at < delay {
                        true => 0.0,
                        false => (((at - delay) / duration) as f32).min(1.0),
                    }
                }
                false => 0.0,
            },
            Cycle::Turn { period } => match period > 0.0 {
                true => ((elapsed % period) / period) as f32,
                false => 0.0,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CubicSegment {
    pub begin: Seconds,
    pub constant: f32,
    pub linear: f32,
    pub quadratic: f32,
    pub cubic: f32,
}

impl CubicSegment {
    #[must_use]
    pub fn at(self, offset: Seconds) -> f32 {
        let t = offset as f32;
        self.constant + t * (self.linear + t * (self.quadratic + t * self.cubic))
    }
}

impl Cycle {
    #[must_use]
    pub fn pulse_segments(period: Seconds, floor: f32, segments: u32) -> Vec<CubicSegment> {
        let period = period.max(f64::EPSILON);
        let segments = segments.max(1);
        let floor = f64::from(floor.clamp(0.0, 1.0));
        let middle = (1.0 + floor) * 0.5;
        let swing = (1.0 - floor) * 0.5;
        let omega = std::f64::consts::TAU / period;
        let value = |t: f64| middle + swing * (omega * t).cos();
        let slope = |t: f64| -swing * omega * (omega * t).sin();
        let step = period / f64::from(segments);
        (0..segments)
            .map(|segment| {
                let begin = step * f64::from(segment);
                let end = begin + step;
                let (start, finish) = (value(begin), value(end));
                let (leaving, arriving) = (slope(begin), slope(end));
                let rise = (finish - start) / step;
                CubicSegment {
                    begin,
                    constant: start as f32,
                    linear: leaving as f32,
                    quadratic: ((3.0 * rise - 2.0 * leaving - arriving) / step) as f32,
                    cubic: ((leaving + arriving - 2.0 * rise) / (step * step)) as f32,
                }
            })
            .collect()
    }
}

impl Cycle {
    #[must_use]
    pub fn holds_for(self, elapsed: Seconds) -> Option<Seconds> {
        match self {
            Cycle::Pulse { .. } | Cycle::Turn { .. } => None,
            Cycle::Sweep { delay, duration } => match duration > 0.0 && delay > 0.0 {
                true => {
                    let at = elapsed.max(0.0) % (delay + duration);
                    (at < delay).then_some(delay - at)
                }
                false => None,
            },
        }
    }
}

#[derive(Debug)]
pub struct CycleSet<K> {
    anchors: HashMap<K, (Cycle, Seconds)>,
    seen: Vec<K>,
}

impl<K> Default for CycleSet<K> {
    fn default() -> Self {
        Self {
            anchors: HashMap::new(),
            seen: Vec::new(),
        }
    }
}

impl<K: Copy + Eq + Hash> CycleSet<K> {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin_frame(&mut self) {
        self.seen.clear();
    }

    pub fn end_frame(&mut self) {
        let seen = &self.seen;
        self.anchors.retain(|key, _| seen.contains(key));
    }

    #[must_use]
    pub fn active(&self) -> bool {
        self.anchors.values().any(|(cycle, _)| cycle.moves())
    }

    pub fn clear(&mut self) {
        self.anchors.clear();
        self.seen.clear();
    }

    pub fn sample(&mut self, key: K, cycle: Cycle, now: Seconds) -> f32 {
        if !self.seen.contains(&key) {
            self.seen.push(key);
        }
        let entry = self.anchors.entry(key).or_insert((cycle, now));
        if entry.0 != cycle {
            *entry = (cycle, now);
        }
        cycle.value(now - entry.1)
    }

    #[must_use]
    pub fn holds_for(&self, key: K, now: Seconds) -> Option<Seconds> {
        let (cycle, anchor) = self.anchors.get(&key)?;
        cycle.holds_for(now - anchor)
    }
}
