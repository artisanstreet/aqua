use aqua_core::{Phase, ScrollDelta, ScrollPhase};
use aqua_shell::input::WHEEL_NOTCH;
use wayland_client::protocol::wl_pointer::{Axis, AxisSource};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Axes {
    source: Option<AxisSource>,
    value: [f64; 2],
    value120: [i32; 2],
    discrete: [i32; 2],
    stopped: [bool; 2],
}

fn index(axis: Axis) -> usize {
    match axis {
        Axis::HorizontalScroll => 0,
        _ => 1,
    }
}

fn clamp_i16(value: i32) -> i16 {
    i16::try_from(value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)))
        .expect("invariant: the value was clamped into i16")
}

impl Axes {
    pub(super) fn source(&mut self, source: AxisSource) {
        self.source = Some(source);
    }

    pub(super) fn moved(&mut self, axis: Axis, value: f64) {
        self.value[index(axis)] += value;
    }

    pub(super) fn discrete(&mut self, axis: Axis, steps: i32) {
        self.discrete[index(axis)] += steps;
    }

    pub(super) fn value120(&mut self, axis: Axis, value: i32) {
        self.value120[index(axis)] += value;
    }

    pub(super) fn stopped(&mut self, axis: Axis) {
        self.stopped[index(axis)] = true;
    }

    fn delta(self) -> Option<ScrollDelta> {
        let notches = |index: usize| match (self.value120[index], self.discrete[index]) {
            (0, 0) => None,
            (0, discrete) => Some(discrete.saturating_mul(120)),
            (value120, _) => Some(value120),
        };
        let wheel = self
            .source
            .is_none_or(|source| source == AxisSource::Wheel || source == AxisSource::WheelTilt);
        let lines = |value: Option<i32>| {
            value.map_or(0.0, |value| f32::from(clamp_i16(value)) / WHEEL_NOTCH)
        };
        let delta = match (wheel, notches(0), notches(1)) {
            (true, horizontal, vertical) if horizontal.is_some() || vertical.is_some() => {
                ScrollDelta::Lines {
                    x: lines(horizontal),
                    y: lines(vertical),
                }
            }
            _ => ScrollDelta::Pixels {
                x: self.value[0] as f32,
                y: self.value[1] as f32,
            },
        };
        (!delta.is_zero()).then_some(delta)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Contact {
    axes: [bool; 2],
}

const STILL: ScrollDelta = ScrollDelta::Pixels { x: 0.0, y: 0.0 };

impl Contact {
    fn touching(self) -> bool {
        self.axes != [false; 2]
    }

    pub(super) fn frame(
        &mut self,
        axes: Axes,
    ) -> impl Iterator<Item = (ScrollDelta, ScrollPhase)> + use<> {
        let before = self.touching();
        let fingers = axes.source == Some(AxisSource::Finger);
        for index in 0..2 {
            let moved = fingers && axes.value[index] != 0.0;
            self.axes[index] = (self.axes[index] || moved) && !axes.stopped[index];
        }
        let phase = match (fingers, before) {
            (false, _) => ScrollPhase::NotReported,
            (true, false) => ScrollPhase::Contact(Phase::Began),
            (true, true) => ScrollPhase::Contact(Phase::Changed),
        };
        let moved = axes.delta().map(|delta| (delta, phase));
        let began = before || (fingers && moved.is_some());
        let ended =
            (began && !self.touching()).then_some((STILL, ScrollPhase::Contact(Phase::Ended)));
        moved.into_iter().chain(ended)
    }

    pub(super) fn cancel(&mut self) -> Option<(ScrollDelta, ScrollPhase)> {
        std::mem::take(self)
            .touching()
            .then_some((STILL, ScrollPhase::Contact(Phase::Cancelled)))
    }
}
