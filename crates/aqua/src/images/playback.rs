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
type Source = Box<dyn Iterator<Item = Frame>>;

pub(super) struct Playback {
    source: Source,
    deadline: Option<Instant>,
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
        let source = Box::new(stream.playback());
        Ok(Self {
            source,
            deadline: None,
            delay: stream.delay(),
            sequence: 0,
            image: Arc::clone(stream.poster()),
        })
    }

    pub fn pause(&mut self) {
        self.deadline = None;
    }

    pub fn sample(
        &mut self,
        now: Instant,
        active: bool,
    ) -> Result<(usize, Option<Instant>), ImageAssetError> {
        if !active {
            self.pause();
            return Ok((self.sequence, None));
        }
        let due = *self.deadline.get_or_insert(now + self.delay);
        if now >= due {
            #[cfg(not(target_arch = "wasm32"))]
            let Some(frame) = self.source.take()?
            else {
                return Ok((self.sequence, None));
            };
            #[cfg(target_arch = "wasm32")]
            let frame = self
                .source
                .next()
                .expect("invariant: animation preview loops continuously");
            let frame = frame.map_err(super::decode_failure)?;
            self.image = Arc::new(frame.image);
            self.sequence = self.sequence.wrapping_add(1);
            self.delay = frame.delay;
            self.deadline = Some(if due + self.delay <= now {
                now + self.delay
            } else {
                due + self.delay
            });
        }
        Ok((self.sequence, self.deadline))
    }
}
