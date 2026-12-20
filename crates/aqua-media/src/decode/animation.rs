use std::io::{BufRead, Cursor, Seek};
use std::num::NonZeroU32;
use std::time::Duration;

use image::{AnimationDecoder, ImageDecoder};

use super::color::{ColorSpace, Conversion};
use super::{DecodedImage, MediaError, MAX_IMAGE_DIM};

mod repeat;
pub mod stored;
pub mod stream;

const MAX_PREVIEW_FRAMES: usize = 512;
pub type FrameStream<'a> = Box<dyn Iterator<Item = Result<AnimationFrame, MediaError>> + 'a>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimationLoops {
    Infinite,
    Count(NonZeroU32),
}

#[derive(Debug, Clone)]
pub struct AnimationFrame {
    pub image: DecodedImage,
    pub delay: Duration,
}

#[derive(Debug, Clone)]
pub struct DecodedAnimation<Frame = AnimationFrame> {
    frames: Vec<Frame>,
    ends: Vec<u128>,
    loops: AnimationLoops,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnimationSample {
    pub frame: usize,
    pub next_frame_at: Option<Duration>,
    pub complete: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct AnimationBudget {
    pub max_bytes: u64,
    pub max_frames: usize,
    pub minimum_delay: Duration,
}

impl Default for AnimationBudget {
    fn default() -> Self {
        Self {
            max_bytes: 64 * 1024 * 1024,
            max_frames: 512,
            minimum_delay: Duration::from_millis(10),
        }
    }
}

impl DecodedAnimation {
    pub fn new(frames: Vec<AnimationFrame>, loops: AnimationLoops) -> Result<Self, MediaError> {
        if frames.is_empty() {
            return Err(MediaError::Decode("animation has no frames".into()));
        }
        let mut elapsed = Duration::ZERO;
        let mut ends = Vec::with_capacity(frames.len());
        for frame in &frames {
            if frame.delay.is_zero() {
                return Err(MediaError::Decode("animation frame delay is zero".into()));
            }
            elapsed = elapsed
                .checked_add(frame.delay)
                .ok_or_else(|| MediaError::Decode("animation duration overflow".into()))?;
            ends.push(elapsed.as_nanos());
        }
        Ok(Self {
            frames,
            ends,
            loops,
        })
    }
}

impl<Frame> DecodedAnimation<Frame> {
    pub fn frames(&self) -> &[Frame] {
        &self.frames
    }

    pub fn loops(&self) -> AnimationLoops {
        self.loops
    }

    pub fn sample(&self, elapsed: Duration) -> AnimationSample {
        if self.frames.len() == 1 {
            return AnimationSample {
                frame: 0,
                next_frame_at: None,
                complete: true,
            };
        }
        let duration = (*self.ends.last().unwrap_or(&1)).max(1);
        let now = elapsed.as_nanos();
        if let AnimationLoops::Count(count) = self.loops
            && now / duration >= u128::from(count.get())
        {
            return AnimationSample {
                frame: self.frames.len() - 1,
                next_frame_at: None,
                complete: true,
            };
        }
        let within = now % duration;
        let frame = self
            .ends
            .partition_point(|end| *end <= within)
            .min(self.frames.len() - 1);
        let next = now - within + self.ends[frame];
        let next_frame_at = u64::try_from(next / 1_000_000_000)
            .ok()
            .map(|seconds| Duration::new(seconds, (next % 1_000_000_000) as u32));
        AnimationSample {
            frame,
            next_frame_at: if self.frames.len() > 1 {
                next_frame_at
            } else {
                None
            },
            complete: false,
        }
    }
}

pub fn decode_preview_gif(bytes: &[u8], max_bytes: u64) -> Result<DecodedAnimation, MediaError> {
    if max_bytes < 4 {
        return Err(MediaError::OverBudget);
    }
    preview_frames(bytes, max_bytes, max_bytes, Ok)
}

pub fn is_animated(bytes: &[u8]) -> bool {
    match super::still::sniff(bytes) {
        Some(super::StillFormat::Gif) => true,
        Some(super::StillFormat::WebP) => {
            bytes.get(12..16) == Some(b"VP8X") && bytes.get(20).is_some_and(|flags| flags & 2 != 0)
        }
        Some(super::StillFormat::Png) => {
            let mut chunks = &bytes[8..];
            while let Some(header) = chunks.first_chunk::<8>() {
                match &header[4..] {
                    b"acTL" => return true,
                    b"IDAT" | b"IEND" => break,
                    _ => {}
                }
                let length =
                    u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
                let Some(rest) = chunks.get(length.saturating_add(12)..) else {
                    break;
                };
                chunks = rest;
            }
            false
        }
        #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
        Some(super::StillFormat::Avif) => super::still::brands(bytes).any(|brand| brand == b"avis"),
        _ => false,
    }
}

fn managed(
    conversion: &Conversion,
    image: image::DynamicImage,
) -> Result<DecodedImage, MediaError> {
    let image = conversion.apply(image)?.into_rgba8();
    Ok(
        DecodedImage::from_rgba(image.width(), image.height(), image.into_raw())?
            .in_space(conversion.space()),
    )
}

fn declared_loops<'a>(decoder: &impl AnimationDecoder<'a>) -> AnimationLoops {
    match decoder.loop_count() {
        image::metadata::LoopCount::Infinite => AnimationLoops::Infinite,
        image::metadata::LoopCount::Finite(count) => AnimationLoops::Count(count),
    }
}

fn image_frames<'a>(
    decoder: impl AnimationDecoder<'a>,
    loops: AnimationLoops,
    conversion: Conversion,
) -> (AnimationLoops, FrameStream<'a>) {
    let frames = decoder.into_frames().map(move |frame| {
        let frame = frame.map_err(decode_error)?;
        let delay = Duration::from(frame.delay());
        let image = image::DynamicImage::ImageRgba8(frame.into_buffer());
        Ok(AnimationFrame {
            image: managed(&conversion, image)?,
            delay,
        })
    });
    (loops, Box::new(frames))
}

fn embedded(decoder: &mut impl ImageDecoder) -> Result<Conversion, MediaError> {
    super::still::embedded_color(decoder).map(|color| Conversion::new(&color, ColorSpace::Srgb))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimationFormat {
    Gif,
    WebP,
    Png,
}

pub fn reader_frames<'a>(
    mut reader: impl BufRead + Seek + 'a,
    format: AnimationFormat,
    max_bytes: u64,
) -> Result<(AnimationLoops, FrameStream<'a>), MediaError> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIM);
    limits.max_image_height = Some(MAX_IMAGE_DIM);
    limits.max_alloc = Some(max_bytes);
    let frames = match format {
        AnimationFormat::Gif => {
            let loops = repeat::gif_loops(&mut reader)?;
            let mut decoder = image::codecs::gif::GifDecoder::new(reader).map_err(decode_error)?;
            decoder.set_limits(limits).map_err(decode_error)?;
            let conversion = embedded(&mut decoder)?;
            image_frames(decoder, loops, conversion)
        }
        AnimationFormat::WebP => {
            let mut decoder =
                image::codecs::webp::WebPDecoder::new(reader).map_err(decode_error)?;
            decoder.set_limits(limits).map_err(decode_error)?;
            let conversion = embedded(&mut decoder)?;
            let loops = declared_loops(&decoder);
            image_frames(decoder, loops, conversion)
        }
        AnimationFormat::Png => {
            let mut decoder = image::codecs::png::PngDecoder::with_limits(reader, limits)
                .map_err(decode_error)?;
            let conversion = embedded(&mut decoder)?;
            let decoder = decoder.apng().map_err(decode_error)?;
            let loops = declared_loops(&decoder);
            image_frames(decoder, loops, conversion)
        }
    };
    Ok(frames)
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn avif_loops(plays: aqua_avif::Loops) -> AnimationLoops {
    match plays {
        aqua_avif::Loops::Forever => AnimationLoops::Infinite,
        aqua_avif::Loops::Times(times) => match u32::try_from(times.get()) {
            Ok(times) => AnimationLoops::Count(
                NonZeroU32::new(times).expect("invariant: a non-zero play count stays non-zero"),
            ),
            Err(_) => AnimationLoops::Infinite,
        },
    }
}

pub fn frame_stream<'a>(
    bytes: impl AsRef<[u8]> + 'a,
    max_bytes: u64,
) -> Result<(AnimationLoops, FrameStream<'a>), MediaError> {
    if max_bytes < 4 {
        return Err(MediaError::OverBudget);
    }
    let format = match super::still::sniff(bytes.as_ref()) {
        Some(super::StillFormat::Gif) => AnimationFormat::Gif,
        Some(super::StillFormat::WebP) => AnimationFormat::WebP,
        Some(super::StillFormat::Png) => AnimationFormat::Png,
        #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
        Some(super::StillFormat::Avif) => {
            let max_pixels = max_bytes.min(64 * 1024 * 1024) / 4;
            if max_pixels == 0 {
                return Err(MediaError::OverBudget);
            }
            let error = |error: aqua_avif::AvifError| MediaError::Decode(error.to_string());
            let samples = bytes.as_ref().len();
            let (plays, sequence) =
                aqua_avif::sequence(bytes, max_pixels, samples).map_err(error)?;
            let mut conversion = None;
            let frames: FrameStream<'_> = Box::new(sequence.map(move |sample| {
                let (decoded, delay) = sample.map_err(error)?;
                let conversion = conversion.get_or_insert_with(|| {
                    Conversion::new(&super::still::avif_color(&decoded.color), ColorSpace::Srgb)
                });
                let image =
                    super::still::avif_image(decoded.width, decoded.height, decoded.samples)?;
                Ok(AnimationFrame {
                    image: managed(conversion, image)?,
                    delay,
                })
            }));
            return Ok((avif_loops(plays), frames));
        }
        _ => return Err(MediaError::UnsupportedFormat),
    };
    reader_frames(Cursor::new(bytes), format, max_bytes)
}

fn preview_frames<Frame>(
    bytes: &[u8],
    max_bytes: u64,
    max_expanded: u64,
    mut store: impl FnMut(AnimationFrame) -> Result<Frame, MediaError>,
) -> Result<DecodedAnimation<Frame>, MediaError> {
    let mut frames = Vec::new();
    let mut ends = Vec::new();
    let mut expanded = 0u64;
    let mut elapsed = Duration::ZERO;
    let (loops, source) = frame_stream(bytes, max_bytes.min(64 * 1024 * 1024))?;
    for frame in source {
        if frames.len() >= MAX_PREVIEW_FRAMES {
            return Err(MediaError::OverBudget);
        }
        let frame = frame?;
        expanded = expanded
            .checked_add(frame.image.pixels().len() as u64)
            .ok_or(MediaError::OverBudget)?;
        if expanded > max_expanded {
            return Err(MediaError::OverBudget);
        }
        elapsed = elapsed
            .checked_add(frame.delay)
            .ok_or(MediaError::OverBudget)?;
        ends.push(elapsed.as_nanos());
        frames.push(store(frame)?);
    }
    if frames.is_empty() {
        return Err(MediaError::Decode("animation has no frames".into()));
    }
    Ok(DecodedAnimation {
        frames,
        ends,
        loops,
    })
}

pub fn decode_animation(
    bytes: &[u8],
    budget: AnimationBudget,
) -> Result<DecodedAnimation, MediaError> {
    if budget.max_frames == 0 || budget.max_bytes < 4 || budget.minimum_delay.is_zero() {
        return Err(MediaError::OverBudget);
    }
    if !is_animated(bytes) {
        return still(bytes, budget);
    }
    let (loops, source) = frame_stream(bytes, budget.max_bytes)?;
    let mut frames = Vec::new();
    let mut remaining = budget.max_bytes;
    for frame in source {
        if frames.len() >= budget.max_frames {
            return Err(MediaError::OverBudget);
        }
        let mut frame = frame?;
        remaining = remaining
            .checked_sub(frame.image.pixels().len() as u64)
            .ok_or(MediaError::OverBudget)?;
        frame.delay = frame.delay.max(budget.minimum_delay);
        frames.push(frame);
    }
    DecodedAnimation::new(frames, loops)
}

fn still(bytes: &[u8], budget: AnimationBudget) -> Result<DecodedAnimation, MediaError> {
    let (width, height) = super::still::dimensions(bytes)?;
    if u64::from(width) * u64::from(height) * 4 > budget.max_bytes {
        return Err(MediaError::OverBudget);
    }
    let image = super::decode_bytes(bytes)?;
    if image.pixels.len() as u64 > budget.max_bytes {
        return Err(MediaError::OverBudget);
    }
    DecodedAnimation::new(
        vec![AnimationFrame {
            image,
            delay: budget.minimum_delay,
        }],
        AnimationLoops::Count(NonZeroU32::MIN),
    )
}

fn decode_error(error: image::ImageError) -> MediaError {
    match error {
        image::ImageError::Limits(_) => MediaError::OverBudget,
        error => MediaError::Decode(super::truncate(error.to_string())),
    }
}
