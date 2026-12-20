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
    let rest = match demand.inbox {
        true => Plan::Task,
        false => Plan::Idle,
    };
    match (demand.frame_in, demand.visibility, demand.gpu) {
        (None, ..) | (Some(_), Visibility::Hidden, _) => rest,
        (Some(_), Visibility::Shown, Gpu::Busy) => match demand.inbox {
            true => Plan::Task,
            false => Plan::AwaitGpu,
        },
        (Some(wait), Visibility::Shown, Gpu::Ready) if wait <= demand.refresh => Plan::Frame,
        (Some(_), Visibility::Shown, Gpu::Ready) if demand.inbox => Plan::Task,
        (Some(wait), Visibility::Shown, Gpu::Ready) => Plan::Timer(wait - demand.refresh),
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
        let mut sorted = self.samples.clone();
        sorted.sort_unstable();
        let fastest = *sorted.first()?;
        let consecutive: Vec<Duration> = sorted
            .into_iter()
            .filter(|sample| sample.as_secs_f64() < fastest.as_secs_f64() * 1.5)
            .collect();
        (consecutive.len() >= 3).then(|| consecutive[consecutive.len() / 2])
    }
}
