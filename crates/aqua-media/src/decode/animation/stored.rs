use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use super::{preview_frames, AnimationFrame, DecodedAnimation, DecodedImage, MediaError};

type Block = [u8; 256];

#[derive(Debug, Clone)]
enum Pixels {
    Whole(DecodedImage),
    Shared {
        width: u32,
        height: u32,
        blocks: Box<[Arc<Block>]>,
        tail: Box<[u8]>,
    },
}

#[derive(Debug, Clone)]
pub struct Frame {
    pub delay: Duration,
    pixels: Pixels,
}

#[derive(Debug, Clone)]
pub struct Animation {
    timeline: DecodedAnimation<Frame>,
    bytes: u64,
}

impl From<DecodedAnimation> for Animation {
    fn from(animation: DecodedAnimation) -> Self {
        let bytes = animation
            .frames
            .iter()
            .map(|frame| frame.image.pixels().len() as u64)
            .sum();
        let frames = animation.frames.into_iter().map(Frame::whole).collect();
        Self {
            timeline: DecodedAnimation {
                frames,
                ends: animation.ends,
                loops: animation.loops,
            },
            bytes,
        }
    }
}

impl Animation {
    pub fn preview(bytes: &[u8], budget: u64) -> Result<Self, MediaError> {
        if budget < 4 {
            return Err(MediaError::OverBudget);
        }
        let mut dictionary = HashSet::<Arc<Block>>::new();
        let mut remaining = budget;
        let mut timeline = preview_frames(bytes, budget, 512 * 1024 * 1024, |frame| {
            let image = &frame.image;
            let (source, tail) = image.pixels().as_chunks::<256>();
            if remaining == budget || source.is_empty() {
                reserve(&mut remaining, image.pixels().len())?;
                return Ok(Frame::whole(frame));
            }
            reserve(
                &mut remaining,
                source.len() * size_of::<Arc<Block>>() + tail.len(),
            )?;
            let mut blocks = Vec::with_capacity(source.len());
            for block in source {
                let shared = match dictionary.get(block) {
                    Some(known) => Arc::clone(known),
                    None => {
                        reserve(&mut remaining, size_of::<Block>() + 2 * size_of::<usize>())?;
                        let new = Arc::new(*block);
                        dictionary.insert(Arc::clone(&new));
                        new
                    }
                };
                blocks.push(shared);
            }
            Ok(Frame {
                delay: frame.delay,
                pixels: Pixels::Shared {
                    width: image.width(),
                    height: image.height(),
                    blocks: blocks.into_boxed_slice(),
                    tail: tail.into(),
                },
            })
        })?;
        if timeline.ends.last() == Some(&0) {
            let delay = Duration::from_millis(100);
            for (index, (frame, end)) in timeline
                .frames
                .iter_mut()
                .zip(&mut timeline.ends)
                .enumerate()
            {
                frame.delay = delay;
                *end = (index + 1) as u128 * delay.as_nanos();
            }
        }
        Ok(Self {
            timeline,
            bytes: budget - remaining,
        })
    }

    pub fn frames(&self) -> &[Frame] {
        self.timeline.frames()
    }

    pub fn first(&self) -> &DecodedImage {
        match &self.frames()[0].pixels {
            Pixels::Whole(image) => image,
            Pixels::Shared { .. } => unreachable!("invariant: the first frame is kept whole"),
        }
    }

    pub fn loops(&self) -> super::AnimationLoops {
        self.timeline.loops()
    }

    pub fn sample(&self, elapsed: Duration) -> super::AnimationSample {
        self.timeline.sample(elapsed)
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

fn reserve(remaining: &mut u64, size: usize) -> Result<(), MediaError> {
    *remaining = remaining
        .checked_sub(size as u64)
        .ok_or(MediaError::OverBudget)?;
    Ok(())
}

impl Frame {
    fn whole(frame: AnimationFrame) -> Self {
        Self {
            delay: frame.delay,
            pixels: Pixels::Whole(frame.image),
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        match &self.pixels {
            Pixels::Whole(image) => (image.width(), image.height()),
            Pixels::Shared { width, height, .. } => (*width, *height),
        }
    }

    pub fn is_opaque(&self) -> bool {
        let opaque = |bytes: &[u8]| bytes.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255);
        match &self.pixels {
            Pixels::Whole(image) => opaque(image.pixels()),
            Pixels::Shared { blocks, tail, .. } => {
                opaque(tail) && blocks.iter().all(|block| opaque(block.as_slice()))
            }
        }
    }

    pub fn rgba(&self) -> Arc<[u8]> {
        match &self.pixels {
            Pixels::Whole(image) => image.shared_pixels(),
            Pixels::Shared { blocks, tail, .. } => {
                let len = blocks.len() * size_of::<Block>() + tail.len();
                let mut bytes: Arc<[u8]> = std::iter::repeat_n(0u8, len).collect();
                let dst =
                    Arc::get_mut(&mut bytes).expect("invariant: a freshly collected Arc is unique");
                let mut offset = 0;
                for block in blocks {
                    let end = offset + size_of::<Block>();
                    dst[offset..end].copy_from_slice(block.as_slice());
                    offset = end;
                }
                dst[offset..].copy_from_slice(tail);
                bytes
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_frame_with_zero_blocks_copies_tail_cleanly() {
        let frame = Frame {
            delay: Duration::from_millis(16),
            pixels: Pixels::Shared {
                width: 2,
                height: 1,
                blocks: Box::new([]),
                tail: Box::from([1, 2, 3, 4, 5, 6, 7, 8]),
            },
        };
        assert_eq!(frame.rgba().as_ref(), &[1, 2, 3, 4, 5, 6, 7, 8]);
    }
}
