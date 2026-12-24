pub mod animation;
pub mod browser;
pub mod color;
pub mod still;

pub use color::ColorSpace;
pub use still::{decode_still, decode_still_in, Detail, Still, StillFormat};

use std::collections::VecDeque;
use std::io::{BufRead, Read, Seek};
use std::sync::Arc;

use aqua_core::id::{ImageId, RawId};
use aqua_core::scene::LAYER_MAX_GENERATION;

pub const MAX_IMAGE_DIM: u32 = 8192;
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub const MAX_IMAGE_PIXELS: u64 = 64 * 1024 * 1024;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub const MAX_IMAGE_PIXELS: u64 = 16 * 1024 * 1024;
pub const MAX_SVG_SOURCE_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_SVG_NODES: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReaderFormat {
    Still(StillFormat),
    Animation(animation::AnimationFormat),
    Buffered,
}

pub fn reader_format(reader: &mut (impl BufRead + Seek)) -> Result<ReaderFormat, MediaError> {
    use animation::AnimationFormat;
    let io = |error: std::io::Error| MediaError::Decode(format!("read image header: {error}"));
    let mut header = Vec::with_capacity(1024);
    reader
        .by_ref()
        .take(1024)
        .read_to_end(&mut header)
        .map_err(io)?;
    reader.rewind().map_err(io)?;
    let format = match still::sniff(&header) {
        Some(StillFormat::Gif) => ReaderFormat::Animation(AnimationFormat::Gif),
        Some(StillFormat::WebP) if animation::is_animated(&header) => {
            ReaderFormat::Animation(AnimationFormat::WebP)
        }
        Some(StillFormat::Png) => {
            let animated =
                image::codecs::png::PngDecoder::with_limits(&mut *reader, still::decoder_limits())
                    .and_then(|decoder| decoder.is_apng())
                    .map_err(|error| MediaError::Decode(error.to_string()))?;
            reader.rewind().map_err(io)?;
            if animated {
                ReaderFormat::Animation(AnimationFormat::Png)
            } else {
                ReaderFormat::Still(StillFormat::Png)
            }
        }
        Some(StillFormat::Avif | StillFormat::Heic) => ReaderFormat::Buffered,
        None if is_svg(&header) || header.get(4..8) == Some(b"ftyp") => ReaderFormat::Buffered,
        None if header.is_empty() => return Err(MediaError::Empty),
        None => return Err(MediaError::UnsupportedFormat),
        Some(still) => ReaderFormat::Still(still),
    };
    Ok(format)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaError {
    Empty,
    UnsupportedFormat,
    Decode(String),
    DimensionsTooLarge(u32, u32),
    TooManyPixels(u64),
    OverBudget,
    UnknownImage,
    StaleHandle,
    Gpu(String),
}

impl std::fmt::Display for MediaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MediaError::Empty => write!(f, "media: empty input"),
            MediaError::UnsupportedFormat => {
                #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
                let enabled =
                    "png, jpeg, webp, gif, bmp, tiff, ico, heic, and avif through the browser";
                #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
                let enabled = "png, jpeg, webp, gif, bmp, tiff, ico, avif, heic";
                write!(f, "media: unsupported format (enabled: {enabled})")
            }
            MediaError::Decode(m) => write!(f, "media: decode failed: {m}"),
            MediaError::DimensionsTooLarge(w, h) => {
                write!(f, "media: dimensions {w}x{h} exceed the cap")
            }
            MediaError::TooManyPixels(n) => write!(f, "media: {n} pixels exceed the cap"),
            MediaError::OverBudget => write!(f, "media: cache budget exceeded"),
            MediaError::UnknownImage => write!(f, "media: unknown image handle"),
            MediaError::StaleHandle => write!(f, "media: stale image handle"),
            MediaError::Gpu(m) => write!(f, "media: gpu error: {m}"),
        }
    }
}

impl std::error::Error for MediaError {}

#[derive(Clone, Debug)]
pub struct DecodedImage {
    width: u32,
    height: u32,
    pixels: Arc<[u8]>,
    space: ColorSpace,
}

pub fn pixel_count(width: u32, height: u32) -> Result<usize, MediaError> {
    if width == 0 || height == 0 {
        return Err(MediaError::Decode("zero-sized image".into()));
    }
    if width > MAX_IMAGE_DIM || height > MAX_IMAGE_DIM {
        return Err(MediaError::DimensionsTooLarge(width, height));
    }
    let count = u64::from(width) * u64::from(height);
    if count > MAX_IMAGE_PIXELS {
        return Err(MediaError::TooManyPixels(count));
    }
    Ok(count as usize)
}

impl DecodedImage {
    pub fn from_rgba(width: u32, height: u32, pixels: Vec<u8>) -> Result<Self, MediaError> {
        if pixel_count(width, height)? * 4 != pixels.len() {
            return Err(MediaError::Decode(
                "RGBA byte length does not match image dimensions".into(),
            ));
        }
        Ok(Self {
            width,
            height,
            pixels: Arc::from(pixels),
            space: ColorSpace::Srgb,
        })
    }

    pub fn from_shared_rgba(
        width: u32,
        height: u32,
        pixels: Arc<[u8]>,
    ) -> Result<Self, MediaError> {
        if pixel_count(width, height)? * 4 != pixels.len() {
            return Err(MediaError::Decode(
                "RGBA byte length does not match image dimensions".into(),
            ));
        }
        Ok(Self {
            width,
            height,
            pixels,
            space: ColorSpace::Srgb,
        })
    }

    pub fn in_space(self, space: ColorSpace) -> Self {
        Self { space, ..self }
    }

    pub fn color_space(&self) -> ColorSpace {
        self.space
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn into_pixels(self) -> Vec<u8> {
        self.pixels.to_vec()
    }

    pub fn shared_pixels(&self) -> Arc<[u8]> {
        Arc::clone(&self.pixels)
    }

    pub fn pixel_at(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = (y as usize * self.width as usize + x as usize) * 4;
        Some([
            self.pixels[i],
            self.pixels[i + 1],
            self.pixels[i + 2],
            self.pixels[i + 3],
        ])
    }
}

pub fn is_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    let text = match std::str::from_utf8(head) {
        Ok(text) => text,
        Err(error) => std::str::from_utf8(&head[..error.valid_up_to()]).unwrap_or_default(),
    };
    let text = text.trim_start_matches('\u{feff}').trim_start();
    text.starts_with('<') && text.contains("<svg")
}

pub fn is_gif(bytes: &[u8]) -> bool {
    matches!(image::guess_format(bytes), Ok(image::ImageFormat::Gif))
}

pub fn decode_svg_preview(bytes: &[u8], detail: Detail) -> Result<Still, MediaError> {
    let tree = svg_tree(bytes, 64 * 1024 * 1024)?;
    let size = tree.size();
    let source = (
        (size.width() * 2.0).ceil() as u32,
        (size.height() * 2.0).ceil() as u32,
    );
    let (width, height) = detail.fit(source);
    let image = raster_svg(&tree, width, height)?;
    Ok(Still { image, source })
}

fn svg_tree(bytes: &[u8], max_bytes: u64) -> Result<resvg::usvg::Tree, MediaError> {
    if bytes.len() > MAX_SVG_SOURCE_BYTES {
        return Err(MediaError::OverBudget);
    }
    let source = std::str::from_utf8(bytes)
        .map_err(|error| MediaError::Decode(format!("invalid UTF-8 SVG: {error}")))?;
    let max_decoded = max_bytes.min(64 * 1024 * 1024);
    let limits = crate::svg::SvgLimits {
        max_source_bytes: MAX_SVG_SOURCE_BYTES,
        max_nodes: MAX_SVG_NODES,
        max_embedded_bytes: usize::try_from(max_decoded)
            .unwrap_or(usize::MAX)
            .min(MAX_SVG_SOURCE_BYTES),
        max_embedded_dim: MAX_IMAGE_DIM,
        max_embedded_pixels: MAX_IMAGE_PIXELS,
        max_embedded_decoded_bytes: max_decoded,
        allow_embedded_images: true,
    };
    crate::svg::parse_tree(source, &limits).map_err(|error| match error {
        crate::svg::SvgError::TooLarge | crate::svg::SvgError::EmbeddedImageOverBudget => {
            MediaError::OverBudget
        }
        crate::svg::SvgError::Invalid(message) => MediaError::Decode(message),
        crate::svg::SvgError::ExternalResource => {
            MediaError::Decode("external SVG resource references are not allowed".into())
        }
        crate::svg::SvgError::EmbeddedImageInvalid => {
            MediaError::Decode("invalid embedded SVG image".into())
        }
    })
}

pub fn decode_svg(bytes: &[u8], max_bytes: u64) -> Result<DecodedImage, MediaError> {
    let tree = svg_tree(bytes, max_bytes)?;
    let width = tree.size().width() * 2.0;
    let height = tree.size().height() * 2.0;
    if !width.is_finite()
        || !height.is_finite()
        || width.ceil() > MAX_IMAGE_DIM as f32
        || height.ceil() > MAX_IMAGE_DIM as f32
        || width.ceil() as u64 * height.ceil() as u64 * 4 > max_bytes.min(64 * 1024 * 1024)
    {
        return Err(MediaError::OverBudget);
    }
    raster_svg(&tree, width as u32, height as u32)
}

fn raster_svg(
    tree: &resvg::usvg::Tree,
    width: u32,
    height: u32,
) -> Result<DecodedImage, MediaError> {
    let mut pixmap = tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| MediaError::Decode("zero-sized image".into()))?;
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(
            width as f32 / tree.size().width(),
            height as f32 / tree.size().height(),
        ),
        &mut pixmap.as_mut(),
    );
    let (width, height) = (pixmap.width(), pixmap.height());
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for pixel in pixmap.pixels() {
        let alpha = pixel.alpha();
        let straight = |channel: u8| {
            if alpha == 0 {
                channel
            } else {
                (f32::from(channel) / (f32::from(alpha) / 255.0)) as u8
            }
        };
        pixels.extend_from_slice(&[
            straight(pixel.red()),
            straight(pixel.green()),
            straight(pixel.blue()),
            alpha,
        ]);
    }
    DecodedImage::from_rgba(width, height, pixels)
}

pub fn decode_bytes(bytes: &[u8]) -> Result<DecodedImage, MediaError> {
    still::decode_whole(bytes)
}

fn truncate(mut s: String) -> String {
    if s.len() > 256 {
        s.truncate(256);
        s.push('…');
    }
    s
}

#[derive(Clone, Copy, Debug)]
pub struct MediaBudget {
    pub max_decoded_bytes: u64,
    pub max_images: usize,
}

impl Default for MediaBudget {
    fn default() -> Self {
        Self {
            max_decoded_bytes: 64 * 1024 * 1024,
            max_images: 256,
        }
    }
}

struct Slot {
    generation: u32,
    alive: bool,
    image: DecodedImage,
    bytes: u64,
}

impl std::fmt::Debug for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Slot")
            .field("generation", &self.generation)
            .field("alive", &self.alive)
            .field("bytes", &self.bytes)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
pub struct MediaCache {
    budget: MediaBudget,
    slots: Vec<Slot>,
    free: Vec<(u32, u32)>,
    lru: VecDeque<u32>,
    next_evictions: u64,
}

impl MediaCache {
    pub fn new(budget: MediaBudget) -> Self {
        Self {
            budget,
            ..Default::default()
        }
    }

    pub fn len(&self) -> usize {
        self.slots.iter().filter(|s| s.alive).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn decoded_bytes(&self) -> u64 {
        self.slots.iter().filter(|s| s.alive).map(|s| s.bytes).sum()
    }

    pub fn evictions(&self) -> u64 {
        self.next_evictions
    }

    pub fn decode_and_insert(&mut self, bytes: &[u8]) -> Result<ImageId, MediaError> {
        self.insert(decode_bytes(bytes)?)
    }

    pub fn insert(&mut self, image: DecodedImage) -> Result<ImageId, MediaError> {
        let bytes = image.width as u64 * image.height as u64 * 4;
        if bytes > self.budget.max_decoded_bytes {
            return Err(MediaError::OverBudget);
        }
        while self.decoded_bytes() + bytes > self.budget.max_decoded_bytes
            || self.len() >= self.budget.max_images
        {
            if !self.evict_oldest() {
                return Err(MediaError::OverBudget);
            }
        }
        let (index, generation) = match self.free.pop() {
            Some((index, generation)) => {
                let slot = &mut self.slots[index as usize];
                slot.generation = generation;
                slot.alive = true;
                slot.image = image;
                slot.bytes = bytes;
                (index, generation)
            }
            None => {
                let index = self.slots.len() as u32;
                self.slots.push(Slot {
                    generation: 0,
                    alive: true,
                    image,
                    bytes,
                });
                (index, 0)
            }
        };
        self.touch(index);
        Ok(ImageId::from_raw(RawId { index, generation }))
    }

    pub fn get(&self, id: ImageId) -> Option<&DecodedImage> {
        let raw = id.raw();
        self.slots
            .get(raw.index as usize)
            .filter(|s| s.alive && s.generation == raw.generation && raw.is_valid())
            .map(|s| &s.image)
    }

    pub fn remove(&mut self, id: ImageId) -> bool {
        let raw = id.raw();
        let Some(slot) = self.slots.get_mut(raw.index as usize) else {
            return false;
        };
        if !slot.alive || slot.generation != raw.generation {
            return false;
        }
        self.kill_slot(raw.index);
        true
    }

    fn touch(&mut self, index: u32) {
        self.lru.retain(|&i| i != index);
        self.lru.push_back(index);
    }

    fn evict_oldest(&mut self) -> bool {
        let Some(oldest) = self.lru.pop_front() else {
            return false;
        };
        if !self.slots.get(oldest as usize).is_some_and(|s| s.alive) {
            return true;
        }
        self.kill_slot(oldest);
        self.next_evictions += 1;
        true
    }

    fn kill_slot(&mut self, index: u32) {
        let slot = &mut self.slots[index as usize];
        slot.alive = false;
        slot.bytes = 0;
        slot.image = DecodedImage {
            width: 0,
            height: 0,
            pixels: Arc::from([]),
            space: ColorSpace::Srgb,
        };
        if let Some(next) = next_generation(slot.generation) {
            slot.generation = next;
            self.free.push((index, next));
        }
        self.lru.retain(|&i| i != index);
    }
}

fn next_generation(current: u32) -> Option<u32> {
    (current < LAYER_MAX_GENERATION).then(|| current + 1)
}
