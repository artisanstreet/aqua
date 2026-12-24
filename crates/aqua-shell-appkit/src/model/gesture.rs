use aqua_core::{Gesture, Phase};

pub fn magnify(magnification: f64) -> Gesture {
    Gesture::Magnify {
        ratio: (1.0 + magnification).max(f64::from(f32::EPSILON)) as f32,
    }
}

pub fn rotate(counterclockwise_degrees: f32) -> Gesture {
    Gesture::Rotate {
        clockwise_radians: -counterclockwise_degrees.to_radians(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePhase {
    Absent,
    Resting,
    Active(Phase),
}

impl NativePhase {
    pub fn from_bits(bits: usize) -> Self {
        const BEGAN: usize = 1 << 0;
        const STATIONARY: usize = 1 << 1;
        const CHANGED: usize = 1 << 2;
        const ENDED: usize = 1 << 3;
        const CANCELLED: usize = 1 << 4;
        const MAY_BEGIN: usize = 1 << 5;
        match bits {
            bits if bits & CANCELLED != 0 => Self::Active(Phase::Cancelled),
            bits if bits & ENDED != 0 => Self::Active(Phase::Ended),
            bits if bits & BEGAN != 0 => Self::Active(Phase::Began),
            bits if bits & (CHANGED | STATIONARY) != 0 => Self::Active(Phase::Changed),
            bits if bits & MAY_BEGIN != 0 => Self::Resting,
            _ => Self::Absent,
        }
    }
}
