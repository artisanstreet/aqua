use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Visibility {
    Shown,
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Gpu {
    Ready,
    Busy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Demand {
    pub(super) frame_in: Option<Duration>,
    pub(super) inbox: bool,
    pub(super) service_in: Option<Duration>,
    pub(super) visibility: Visibility,
    pub(super) gpu: Gpu,
    pub(super) refresh: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Plan {
    Frame,
    Task,
    Timer(Duration),
    AwaitGpu,
    Idle,
}

pub(super) fn plan(demand: Demand) -> Plan {
    let rest = match (demand.inbox, demand.service_in) {
        (true, _) | (false, Some(Duration::ZERO)) => Plan::Task,
        (false, Some(wait)) => Plan::Timer(wait),
        (false, None) => Plan::Idle,
    };
    match (demand.frame_in, demand.visibility, demand.gpu) {
        (None, ..) | (Some(_), Visibility::Hidden, _) => rest,
        (Some(_), Visibility::Shown, Gpu::Busy) => match rest {
            Plan::Idle => Plan::AwaitGpu,
            other => other,
        },
        (Some(wait), Visibility::Shown, Gpu::Ready) if wait <= demand.refresh => Plan::Frame,
        (Some(wait), Visibility::Shown, Gpu::Ready) => match rest {
            Plan::Task => Plan::Task,
            Plan::Timer(service) => Plan::Timer(service.min(wait - demand.refresh)),
            _ => Plan::Timer(wait - demand.refresh),
        },
    }
}

const SAMPLES: usize = 8;
const SLOWEST_DISPLAY: Duration = Duration::from_millis(50);
const FASTEST_DISPLAY: Duration = Duration::from_micros(2_000);

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Refresh {
    samples: Vec<Duration>,
    known: Option<Duration>,
}

impl Refresh {
    pub(super) fn observe(&mut self, between_frames: Duration) {
        if !(FASTEST_DISPLAY..=SLOWEST_DISPLAY).contains(&between_frames) {
            return;
        }
        if self.samples.len() == SAMPLES {
            self.samples.remove(0);
        }
        self.samples.push(between_frames);
        if let Some(estimate) = self.estimate() {
            self.known = Some(estimate);
        }
    }

    pub(super) fn interval(&self) -> Option<Duration> {
        self.known
    }

    fn estimate(&self) -> Option<Duration> {
        let mut buffer = [Duration::ZERO; SAMPLES];
        let sorted = &mut buffer[..self.samples.len()];
        sorted.copy_from_slice(&self.samples);
        sorted.sort_unstable();
        let fastest = *sorted.first()?;
        let consecutive = sorted.partition_point(|&gap| gap * 2 < fastest * 3);
        (consecutive >= 3).then(|| sorted[consecutive / 2])
    }
}
