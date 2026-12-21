use std::num::NonZeroU32;
use std::ops::RangeInclusive;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefreshRate(NonZeroU32);

impl RefreshRate {
    pub fn reported(hz: isize) -> Option<Self> {
        match u32::try_from(hz) {
            Ok(rate) => NonZeroU32::new(rate).map(Self),
            Err(_) => None,
        }
    }

    pub fn interval(self) -> Duration {
        Duration::from_secs(1) / self.0.get()
    }

    pub fn interactive(self) -> RangeInclusive<f32> {
        let maximum = self.0.get().min(120) as f32;
        maximum.min(60.0)..=maximum
    }
}
