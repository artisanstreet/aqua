use std::num::NonZeroU32;

use super::animation::AnimationLoops;
use super::still::{Detail, StillFormat};

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod bridge;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub use bridge::{decodes_sequences, sequence, still, yield_now, Player, Sequence, Stream};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    Still(StillFormat),
    Sequence,
    Rust,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extent {
    Detail(Detail),
    Whole,
}

pub fn plan(bytes: &[u8]) -> Plan {
    if super::is_svg(bytes) {
        return Plan::Rust;
    }
    let animated = super::animation::is_animated(bytes);
    match super::still::sniff(bytes) {
        Some(StillFormat::Avif | StillFormat::Png | StillFormat::WebP | StillFormat::Gif)
            if animated =>
        {
            Plan::Sequence
        }
        Some(
            format @ (StillFormat::Png
            | StillFormat::Jpeg
            | StillFormat::WebP
            | StillFormat::Bmp
            | StillFormat::Ico
            | StillFormat::Avif),
        ) => Plan::Still(format),
        Some(StillFormat::Gif | StillFormat::Tiff | StillFormat::Heic) | None => Plan::Rust,
    }
}

pub fn mime(format: StillFormat) -> &'static str {
    match format {
        StillFormat::Png => "image/png",
        StillFormat::Jpeg => "image/jpeg",
        StillFormat::Gif => "image/gif",
        StillFormat::WebP => "image/webp",
        StillFormat::Bmp => "image/bmp",
        StillFormat::Tiff => "image/tiff",
        StillFormat::Ico => "image/x-icon",
        StillFormat::Avif => "image/avif",
        StillFormat::Heic => "image/heic",
    }
}

pub fn loops_from_repetitions(repetitions: f64) -> AnimationLoops {
    let plays = repetitions + 1.0;
    match plays.is_finite() && plays >= 1.0 && plays <= f64::from(u32::MAX) {
        true => AnimationLoops::Count(
            NonZeroU32::new(plays as u32).expect("invariant: at least one play"),
        ),
        false => AnimationLoops::Infinite,
    }
}

pub struct FrameIndices {
    next: u32,
    frames: NonZeroU32,
    plays: AnimationLoops,
}

impl FrameIndices {
    pub fn after_poster(frames: NonZeroU32, plays: AnimationLoops) -> Self {
        Self {
            next: 1,
            frames,
            plays,
        }
    }
}

impl Iterator for FrameIndices {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        if self.next == self.frames.get() {
            if let AnimationLoops::Count(remaining) = self.plays {
                self.plays = AnimationLoops::Count(NonZeroU32::new(remaining.get() - 1)?);
            }
            self.next = 0;
        }
        let index = self.next;
        self.next += 1;
        Some(index)
    }
}
