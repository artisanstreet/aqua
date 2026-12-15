use anyhow::{ensure, Context, Result};
use fakeland::{Event, FrameCapture, Trace};
use fakeland_trace::InputKind;
use fakeland_types::Timestamp;
use serde::Serialize;
use std::collections::HashMap;

use crate::pixels;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StreamEnd {
    InputEdges(u32),
    FinalSample,
    Readback(u64),
    Complete,
}

impl StreamEnd {
    pub fn observe(self, event: &Event, visible: impl FnOnce() -> bool) -> Self {
        match (self, event) {
            (
                Self::InputEdges(n),
                Event::InputSent {
                    kind: InputKind::PointerButton,
                    surface: Some(_),
                    ..
                },
            ) => match n {
                0 | 1 => Self::FinalSample,
                _ => Self::InputEdges(n - 1),
            },
            (Self::FinalSample, Event::Presented { seq, .. }) if visible() => Self::Readback(*seq),
            (
                Self::Readback(last),
                Event::Vblank {
                    seq,
                    dropped: false,
                    ..
                },
            ) if *seq > last => Self::Complete,
            _ => self,
        }
    }
}

pub fn percentile(values: impl IntoIterator<Item = f64>, p: f64) -> f64 {
    let mut values: Vec<_> = values.into_iter().collect();
    values.sort_by(f64::total_cmp);
    let position = (values.len() - 1) as f64 * p;
    let lower = values[position.floor() as usize];
    let upper = values[position.ceil() as usize];
    lower + (upper - lower) * position.fract()
}

#[derive(Serialize)]
pub struct Usage {
    pub processes: u32,
    pub threads: u32,
    pub rss_mib: f64,
    pub peak_rss_mib: f64,
    pub pss_mib: f64,
    pub peak_pss_mib: f64,
    pub peak_swap_mib: f64,
    pub cpu_percent: f64,
    pub samples: usize,
}

pub fn usage(trace: &Trace, processes: u32, start: Timestamp, end: Timestamp) -> Result<Usage> {
    let mut memory = Vec::new();
    let mut proportional = Vec::new();
    let mut counters = Vec::new();
    let mut peak_threads = 0;
    let mut peak_swap = 0;
    for record in &trace.records {
        if !(start..=end).contains(&record.t) {
            continue;
        }
        match record.event {
            Event::ProcessSample {
                rss_bytes, threads, ..
            } => {
                memory.push(rss_bytes as f64 / 1048576.0);
                peak_threads = peak_threads.max(threads);
            }
            Event::ProcessDetail {
                cpu_ns_total,
                pss_bytes,
                swap_bytes,
                ..
            } => {
                peak_swap = peak_swap.max(swap_bytes.unwrap_or_default());
                counters.push((record.t, cpu_ns_total));
                proportional.push(
                    pss_bytes.context("process memory detail is unavailable")? as f64 / 1048576.0,
                );
            }
            _ => {}
        }
    }
    ensure!(
        memory.len() >= 2 && counters.len() >= 2,
        "insufficient process samples"
    );
    let (begin, previous) = counters[0];
    let (finish, current) = counters[counters.len() - 1];
    ensure!(
        counters
            .windows(2)
            .all(|pair| pair[0].0 < pair[1].0 && pair[0].1 <= pair[1].1),
        "invalid CPU counters"
    );
    Ok(Usage {
        processes,
        threads: peak_threads,
        peak_pss_mib: proportional.iter().copied().fold(0.0, f64::max),
        pss_mib: percentile(proportional, 0.5),
        peak_swap_mib: peak_swap as f64 / 1048576.0,
        peak_rss_mib: memory.iter().copied().fold(0.0, f64::max),
        rss_mib: percentile(memory.iter().copied(), 0.5),
        cpu_percent: (current - previous) as f64 * 100.0 / (finish.0 - begin.0) as f64,
        samples: memory.len(),
    })
}

#[derive(Serialize)]
pub struct Frames {
    #[serde(skip)]
    pub first_input: Timestamp,
    #[serde(skip)]
    pub last_display: Timestamp,
    pub requested: u32,
    pub elapsed_ms: f64,
    pub captured: usize,
    pub capture_ms: f64,
    pub pressed_us: Vec<u64>,
    pub released_us: Vec<u64>,
    pub samples: Vec<u32>,
    pub presented_us: Vec<u64>,
    pub input_to_commit_us: Vec<u64>,
    pub input_to_present_us: Vec<u64>,
}

impl Frames {
    pub fn is_isolated(&self) -> bool {
        self.samples.len() == self.requested as usize
            && self
                .presented_us
                .iter()
                .zip(self.pressed_us.iter().skip(1))
                .all(|(presented, next)| presented <= next)
    }

    pub fn fps(&self) -> f64 {
        self.samples.len() as f64 * 1000.0 / self.elapsed_ms
    }

    pub fn intervals(&self) -> impl Iterator<Item = f64> + '_ {
        self.presented_us
            .windows(2)
            .map(|times| (times[1] - times[0]) as f64 / 1000.0)
    }

    pub fn final_update_ms(&self) -> f64 {
        *self.input_to_present_us.last().unwrap() as f64 / 1000.0
    }
}

#[derive(Serialize)]
pub struct Delivery {
    pub requested: usize,
    pub displayed: usize,
    pub within_one_period: usize,
    pub within_two_periods: usize,
    pub median_cpu_ms_per_update: f64,
}

pub fn delivery<'a>(
    hz: u32,
    streams: impl IntoIterator<Item = (&'a Frames, f64)>,
) -> Result<Delivery> {
    ensure!(hz > 0, "refresh rate must be positive");
    let first = 1_000_000 / u64::from(hz);
    let second = 2_000_000 / u64::from(hz);
    let mut requested = 0;
    let mut displayed = 0;
    let mut within_one_period = 0;
    let mut within_two_periods = 0;
    let mut costs = Vec::new();
    for (stream, cpu_percent) in streams {
        requested += stream.requested as usize;
        displayed += stream.samples.len();
        costs.push(10.0 * cpu_percent / stream.fps());
        for &time in &stream.input_to_present_us {
            within_one_period += usize::from(time <= first);
            within_two_periods += usize::from(time <= second);
        }
    }
    ensure!(requested > 0, "no sustained input to measure");
    Ok(Delivery {
        requested,
        displayed,
        within_one_period,
        within_two_periods,
        median_cpu_ms_per_update: percentile(costs, 0.5),
    })
}

pub fn frames(
    trace: &Trace,
    capture: FrameCapture,
    initial: u32,
    requested: u32,
    duration_ms: f64,
) -> Result<Frames> {
    ensure!(
        capture.dropped == 0,
        "{} frames lost during capture",
        capture.dropped
    );
    let mut commits = HashMap::new();
    let mut presentations = HashMap::new();
    let mut edges = Vec::new();
    for record in &trace.records {
        match record.event {
            Event::Commit {
                commit,
                buffer: Some(_),
                ..
            } => {
                commits.insert(commit, record.t);
            }
            Event::Presented { surface, seq, .. } => {
                presentations.insert((surface, seq), record.t);
            }
            Event::InputSent {
                kind: InputKind::PointerButton,
                surface: Some(_),
                ..
            } => edges.push(record.t),
            _ => {}
        }
    }
    ensure!(
        requested > 0 && edges.len() == requested as usize * 2,
        "expected {requested} clicks, delivered {} button edges",
        edges.len()
    );
    ensure!(edges.is_sorted(), "button timestamps are out of order");
    let relative_times = |offset| {
        edges
            .iter()
            .skip(offset)
            .step_by(2)
            .map(|t| (t.0 - edges[0].0) / 1000)
            .collect()
    };
    let mut result = Frames {
        first_input: edges[0],
        last_display: edges[0],
        requested,
        elapsed_ms: duration_ms,
        captured: capture.frames.len(),
        capture_ms: capture.cost.as_millis_f64(),
        pressed_us: relative_times(0),
        released_us: relative_times(1),
        samples: Vec::new(),
        presented_us: Vec::new(),
        input_to_commit_us: Vec::new(),
        input_to_present_us: Vec::new(),
    };
    let mut current = initial;
    for (index, frame) in capture.frames.into_iter().enumerate() {
        let sample =
            pixels::identify(&frame.image, current, initial + requested).with_context(|| {
                let cells: Vec<_> = (0..8)
                    .map(|col| frame.image.pixel(col * scene::STEP_X + 5, 0))
                    .collect();
                format!(
                    "frame {index} of {} at {:?}, first cells {cells:?}",
                    result.captured, frame.region
                )
            })?;
        if sample == current {
            continue;
        }
        current = sample;
        let released = edges[2 * (sample - initial) as usize - 1];
        let committed = commits
            .get(&frame.commit)
            .context("missing commit timestamp")?;
        let seq = frame.seq.context("missing display sequence")?;
        let presented = *presentations
            .get(&(frame.surface, seq))
            .context("missing presentation event")?;
        ensure!(
            *committed >= released && presented >= *committed && presented <= frame.time && presented >= result.last_display,
            "sample {sample} has inconsistent timing in ms. Release {}, commit {}, presentation {}, readback {}, sequence {:?}",
            released.since(edges[0]).as_millis_f64(),
            committed.since(edges[0]).as_millis_f64(),
            presented.since(edges[0]).as_millis_f64(),
            frame.time.since(edges[0]).as_millis_f64(),
            frame.seq
        );
        result.last_display = presented;
        result.samples.push(sample);
        result.presented_us.push((presented.0 - edges[0].0) / 1000);
        result
            .input_to_commit_us
            .push((committed.0 - released.0) / 1000);
        result
            .input_to_present_us
            .push((presented.0 - released.0) / 1000);
    }
    ensure!(
        current == initial + requested,
        "last presented sample was {current}, expected {}",
        initial + requested
    );
    ensure!(result.samples.len() >= 2, "too few distinct frames");
    result.elapsed_ms = duration_ms.max(
        result
            .last_display
            .since(result.first_input)
            .as_millis_f64(),
    );
    Ok(result)
}
