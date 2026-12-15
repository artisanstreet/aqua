use super::{
    frame_stream, AnimationFrame, AnimationLoops, DecodedAnimation, FrameStream, MediaError,
};
use std::sync::Arc;
use std::time::Duration;

pub enum Preview {
    Short(DecodedAnimation),
    Streaming(Stream),
}

pub struct Stream {
    encoded: Arc<[u8]>,
    poster: Arc<super::DecodedImage>,
    delay: Duration,
}

const FRAME_BYTES: u64 = super::super::still::MAX_DETAIL_PIXELS * 4;

fn timed(mut frame: AnimationFrame) -> AnimationFrame {
    if frame.delay.is_zero() {
        frame.delay = Duration::from_millis(100);
    }
    frame
}

impl Preview {
    pub fn open(encoded: Arc<[u8]>) -> Result<Self, MediaError> {
        let (_, mut frames) = frame_stream(Arc::clone(&encoded), FRAME_BYTES)?;
        let first = timed(frames.next().ok_or(MediaError::Empty)??);
        let mut short = vec![first];
        if let Some(second) = frames.next() {
            short.push(timed(second?));
            if frames.next().transpose()?.is_some() {
                let first = short.remove(0);
                return Ok(Self::Streaming(Stream {
                    encoded,
                    poster: Arc::new(first.image),
                    delay: first.delay,
                }));
            }
        }
        DecodedAnimation::new(short, AnimationLoops::Infinite).map(Self::Short)
    }
}

impl Stream {
    pub fn bytes(&self) -> u64 {
        self.encoded.len() as u64 + self.poster.pixels().len() as u64
    }

    pub fn poster(&self) -> &Arc<super::DecodedImage> {
        &self.poster
    }

    pub fn delay(&self) -> Duration {
        self.delay
    }

    pub fn playback(&self) -> impl Iterator<Item = Result<AnimationFrame, MediaError>> + use<> {
        let encoded = Arc::clone(&self.encoded);
        let mut current: Option<FrameStream<'static>> = None;
        let mut opening = true;
        std::iter::from_fn(move || {
            if let Some(frame) = current.as_mut().and_then(Iterator::next) {
                return Some(frame.map(timed));
            }
            let (_, mut frames) = match frame_stream(Arc::clone(&encoded), FRAME_BYTES) {
                Ok(stream) => stream,
                Err(error) => return Some(Err(error)),
            };
            if opening {
                opening = false;
                if let Err(error) = frames
                    .next()
                    .ok_or(MediaError::Empty)
                    .and_then(|frame| frame)
                {
                    return Some(Err(error));
                }
            }
            let frame = frames.next().unwrap_or(Err(MediaError::Empty));
            current = Some(frames);
            Some(frame.map(timed))
        })
    }
}
