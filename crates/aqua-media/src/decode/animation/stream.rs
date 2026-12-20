use super::{
    frame_stream, reader_frames, AnimationFormat, AnimationFrame, AnimationLoops, DecodedAnimation,
    FrameStream, MediaError,
};
use std::sync::Arc;
use std::time::Duration;

pub enum Preview {
    Short(DecodedAnimation),
    Streaming(Stream),
}

pub struct Stream {
    encoded: Source,
    poster: Arc<super::DecodedImage>,
    delay: Duration,
    loops: AnimationLoops,
}

#[derive(Clone)]
enum Source {
    Memory(Arc<[u8]>),
    File {
        format: AnimationFormat,
        reopen: Arc<dyn Fn() -> std::io::Result<std::fs::File> + Send + Sync>,
    },
}

impl Source {
    fn frames(&self) -> Result<(AnimationLoops, FrameStream<'static>), MediaError> {
        match self {
            Self::Memory(encoded) => frame_stream(Arc::clone(encoded), FRAME_BYTES),
            Self::File { format, reopen } => {
                let file = reopen()
                    .map_err(|error| MediaError::Decode(format!("open animation: {error}")))?;
                reader_frames(std::io::BufReader::new(file), *format, FRAME_BYTES)
            }
        }
    }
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
        Self::read(Source::Memory(encoded))
    }

    pub fn open_file(
        format: AnimationFormat,
        reopen: impl Fn() -> std::io::Result<std::fs::File> + Send + Sync + 'static,
    ) -> Result<Self, MediaError> {
        Self::read(Source::File {
            format,
            reopen: Arc::new(reopen),
        })
    }

    fn read(encoded: Source) -> Result<Self, MediaError> {
        let (loops, mut frames) = encoded.frames()?;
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
                    loops,
                }));
            }
        }
        DecodedAnimation::new(short, loops).map(Self::Short)
    }
}

impl Stream {
    pub fn bytes(&self) -> u64 {
        let resident = match &self.encoded {
            Source::Memory(bytes) => bytes.len() as u64,
            Source::File { .. } => 0,
        };
        resident + self.poster.pixels().len() as u64
    }

    pub fn poster(&self) -> &Arc<super::DecodedImage> {
        &self.poster
    }

    pub fn delay(&self) -> Duration {
        self.delay
    }

    pub fn loops(&self) -> AnimationLoops {
        self.loops
    }

    pub fn playback(&self) -> impl Iterator<Item = Result<AnimationFrame, MediaError>> + use<> {
        let encoded = self.encoded.clone();
        let mut plays = Plays::new(self.loops);
        let mut current: Option<FrameStream<'static>> = None;
        let mut opening = true;
        std::iter::from_fn(move || {
            if let Some(frame) = current.as_mut().and_then(Iterator::next) {
                return Some(frame.map(timed));
            }
            if !opening && !plays.another() {
                return None;
            }
            let mut frames = match encoded.frames() {
                Ok((_, stream)) => stream,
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

enum Plays {
    Forever,
    Remaining(u32),
}

impl Plays {
    fn new(loops: AnimationLoops) -> Self {
        match loops {
            AnimationLoops::Infinite => Self::Forever,
            AnimationLoops::Count(count) => Self::Remaining(count.get() - 1),
        }
    }

    fn another(&mut self) -> bool {
        match self {
            Self::Forever => true,
            Self::Remaining(0) => false,
            Self::Remaining(left) => {
                *left -= 1;
                true
            }
        }
    }
}
