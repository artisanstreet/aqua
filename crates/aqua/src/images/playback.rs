use super::{DecodedImage, ImageAssetError, MediaError};
use aqua_media::decode::animation::{stream::Stream, AnimationFrame};
use aqua_protocol::Instant;
use std::sync::Arc;
use std::time::Duration;

type Frame = Result<AnimationFrame, MediaError>;

#[cfg(not(target_arch = "wasm32"))]
mod workers;
#[cfg(not(target_arch = "wasm32"))]
pub(super) use workers::Pool;
#[cfg(not(target_arch = "wasm32"))]
use workers::Source;
#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub(super) struct Pool;
#[cfg(target_arch = "wasm32")]
struct Source(Box<dyn Iterator<Item = Frame>>);

#[cfg(target_arch = "wasm32")]
impl Source {
    fn take(&mut self) -> Result<Taken, ImageAssetError> {
        Ok(self.0.next().map_or(Taken::Finished, Taken::Frame))
    }
}

pub(super) enum Taken {
    #[cfg(not(target_arch = "wasm32"))]
    Pending,
    Frame(Frame),
    Finished,
}

enum Clock {
    Paused,
    Due(Instant),
    Finished,
}

pub(super) struct Playback {
    source: Source,
    clock: Clock,
    delay: Duration,
    sequence: usize,
    pub image: Arc<DecodedImage>,
}

impl Playback {
    pub fn start(
        stream: &Arc<Stream>,
        _pool: &mut Pool,
        _id: aqua_core::ImageId,
        _assets: &super::ImageAssets,
    ) -> Result<Self, ImageAssetError> {
        #[cfg(not(target_arch = "wasm32"))]
        let source = _pool.start(_id, stream, _assets)?;
        #[cfg(target_arch = "wasm32")]
        let source = Source(Box::new(stream.playback()));
        Ok(Self {
            source,
            clock: Clock::Paused,
            delay: stream.delay(),
            sequence: 0,
            image: Arc::clone(stream.poster()),
        })
    }

    pub fn pause(&mut self) {
        if let Clock::Due(_) = self.clock {
            self.clock = Clock::Paused;
        }
    }

    pub fn sample(
        &mut self,
        now: Instant,
        active: bool,
    ) -> Result<(usize, Option<Instant>), ImageAssetError> {
        let due = match (&self.clock, active) {
            (Clock::Finished, _) => return Ok((self.sequence, None)),
            (_, false) => {
                self.pause();
                return Ok((self.sequence, None));
            }
            (Clock::Paused, true) => now + self.delay,
            (Clock::Due(due), true) => *due,
        };
        self.clock = Clock::Due(due);
        if now < due {
            return Ok((self.sequence, Some(due)));
        }
        let frame = match self.source.take()? {
            #[cfg(not(target_arch = "wasm32"))]
            Taken::Pending => return Ok((self.sequence, None)),
            Taken::Finished => {
                self.clock = Clock::Finished;
                return Ok((self.sequence, None));
            }
            Taken::Frame(frame) => frame.map_err(super::decode_failure)?,
        };
        self.image = Arc::new(frame.image);
        self.sequence = self.sequence.wrapping_add(1);
        self.delay = frame.delay;
        let next = match due + self.delay <= now {
            true => now + self.delay,
            false => due + self.delay,
        };
        self.clock = Clock::Due(next);
        Ok((self.sequence, Some(next)))
    }
}
