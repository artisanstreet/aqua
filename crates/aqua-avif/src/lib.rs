#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
mod color;
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
mod decoder;
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
mod sequence;
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
mod still;
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub use sequence::{sequence, Loops};
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub use still::decode;

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AvifError {
    Container(String),
    TooManyPixels(u64),
    Decoder(u32),
    Unsupported(&'static str),
}

impl fmt::Display for AvifError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Container(message) => write!(formatter, "avif: {message}"),
            Self::TooManyPixels(pixels) => {
                write!(formatter, "avif: {pixels} pixels exceed the cap")
            }
            Self::Decoder(code) => write!(formatter, "avif: AV1 decoder error {code}"),
            Self::Unsupported(what) => write!(formatter, "avif: unsupported {what}"),
        }
    }
}

impl std::error::Error for AvifError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Cicp {
    pub primaries: u16,
    pub transfer: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Color {
    Icc(Vec<u8>),
    Coded(Cicp),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Samples {
    Eight(Vec<u8>),
    Sixteen(Vec<u16>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub samples: Samples,
    pub color: Color,
}

pub(crate) fn parse(bytes: &[u8]) -> Result<avif_parse::AvifData, AvifError> {
    std::panic::catch_unwind(|| avif_parse::read_avif(&mut &bytes[..]))
        .map_err(|_| AvifError::Container("malformed container".into()))?
        .map_err(|error| AvifError::Container(error.to_string()))
}

pub(crate) fn extent(
    avif: &avif_parse::AvifData,
    max_pixels: u64,
) -> Result<(u32, u32), AvifError> {
    let metadata = avif
        .primary_item_metadata()
        .map_err(|error| AvifError::Container(error.to_string()))?;
    let (width, height) = (
        metadata.max_frame_width.get(),
        metadata.max_frame_height.get(),
    );
    let pixels = u64::from(width) * u64::from(height);
    match pixels > max_pixels {
        true => Err(AvifError::TooManyPixels(pixels)),
        false => Ok((width, height)),
    }
}

fn picture_track(
    movie: &oxideav_heif::sequence::Movie,
) -> Result<&oxideav_heif::sequence::Track, AvifError> {
    movie
        .visual_tracks()
        .find(|track| {
            matches!(&track.handler, b"pict" | b"vide")
                && track
                    .primary_entry()
                    .is_some_and(|entry| entry.entry_type == *b"av01")
        })
        .ok_or(AvifError::Unsupported("missing AV1 picture track"))
}

pub fn dimensions(bytes: &[u8]) -> Result<(u32, u32), AvifError> {
    if bytes.get(4..12) == Some(b"ftypavis") {
        let file = oxideav_heif::HeifFile::from_data(bytes)
            .map_err(|error| AvifError::Container(error.to_string()))?;
        let movie = oxideav_heif::sequence::parse_movie(&file)
            .map_err(|error| AvifError::Container(error.to_string()))?
            .ok_or(AvifError::Unsupported("missing sequence"))?;
        let entry = picture_track(&movie)?
            .primary_entry()
            .expect("invariant: the AV1 picture track has a primary sample entry");
        return Ok((u32::from(entry.width), u32::from(entry.height)));
    }
    extent(&parse(bytes)?, u64::MAX)
}
