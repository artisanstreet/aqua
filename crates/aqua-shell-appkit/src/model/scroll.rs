use crate::model::gesture::NativePhase;
use aqua_core::{Phase, ScrollDelta, ScrollPhase};
use aqua_shell::input::WHEEL_NOTCH;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Wheel {
    Precise { dx: f64, dy: f64 },
    Lines { dx: f64, dy: f64 },
}

fn notch_lines(lines: f64) -> f32 {
    let notches = (lines * f64::from(WHEEL_NOTCH))
        .round()
        .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
    f32::from(notches) / WHEEL_NOTCH
}

pub fn delta(wheel: Wheel) -> Option<ScrollDelta> {
    let delta = match wheel {
        Wheel::Precise { dx, dy } => ScrollDelta::Pixels {
            x: -dx as f32,
            y: -dy as f32,
        },
        Wheel::Lines { dx, dy } => ScrollDelta::Lines {
            x: notch_lines(-dx),
            y: notch_lines(-dy),
        },
    };
    (!delta.is_zero()).then_some(delta)
}

pub fn phase(contact: NativePhase, momentum: NativePhase) -> ScrollPhase {
    match (contact, momentum) {
        (_, NativePhase::Active(phase)) => ScrollPhase::Momentum(phase),
        (NativePhase::Active(phase), _) => ScrollPhase::Contact(phase),
        (
            NativePhase::Absent | NativePhase::Resting,
            NativePhase::Absent | NativePhase::Resting,
        ) => ScrollPhase::NotReported,
    }
}

pub fn scrolled(wheel: Wheel, phase: ScrollPhase) -> Option<ScrollDelta> {
    match (delta(wheel), phase) {
        (Some(delta), _) => Some(delta),
        (
            None,
            ScrollPhase::NotReported
            | ScrollPhase::Contact(Phase::Changed)
            | ScrollPhase::Momentum(Phase::Changed),
        ) => None,
        (None, ScrollPhase::Contact(_) | ScrollPhase::Momentum(_)) => {
            Some(ScrollDelta::Pixels { x: 0.0, y: 0.0 })
        }
    }
}
