use aqua_shell::services::{ClipboardError, ClipboardImage};
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) const TEXT: &[&str] = &[
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "TEXT",
    "STRING",
];
pub(crate) const URI_LIST: &str = "text/uri-list";
pub(crate) const GNOME_FILES: &str = "x-special/gnome-copied-files";
pub(crate) const FILES: &[&str] = &[URI_LIST, GNOME_FILES];
pub(crate) const PNG: &str = "image/png";
pub(crate) const IMAGES: &[&str] = &[PNG];

#[derive(Debug, Clone)]
pub(crate) enum Content {
    Text(String),
    Image(ClipboardImage),
    Files(Vec<PathBuf>),
}

pub(crate) type Bytes = Arc<[u8]>;

#[derive(Debug, Clone)]
pub(crate) struct Encoded {
    pub content: Content,
    pub formats: Vec<(&'static str, Bytes)>,
}

impl Encoded {
    pub(crate) fn new(content: Content) -> Result<Self, ClipboardError> {
        let formats: Vec<(&'static str, Bytes)> = match &content {
            Content::Text(text) => {
                let bytes: Bytes = Arc::from(text.as_bytes());
                TEXT.iter().map(|mime| (*mime, bytes.clone())).collect()
            }
            Content::Image(image) => vec![(PNG, Arc::from(encode_png(image)?))],
            Content::Files(paths) => vec![
                (URI_LIST, Arc::from(uri_list(paths).into_bytes())),
                (GNOME_FILES, Arc::from(gnome_files(paths).into_bytes())),
            ],
        };
        Ok(Self { content, formats })
    }

    pub(crate) fn bytes(&self, mime: &str) -> Option<Bytes> {
        self.formats
            .iter()
            .find(|(offered, _)| *offered == mime)
            .map(|(_, bytes)| bytes.clone())
    }
}

fn file_uris(paths: &[PathBuf]) -> impl Iterator<Item = String> + '_ {
    paths.iter().filter_map(|path| {
        let absolute = match path.is_absolute() {
            true => path.clone(),
            false => std::env::current_dir().ok()?.join(path),
        };
        url::Url::from_file_path(absolute)
            .ok()
            .map(|uri| uri.to_string())
    })
}

pub(crate) fn uri_list(paths: &[PathBuf]) -> String {
    file_uris(paths).map(|uri| uri + "\r\n").collect()
}

pub(crate) fn gnome_files(paths: &[PathBuf]) -> String {
    std::iter::once(String::from("copy"))
        .chain(file_uris(paths))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn parse_files(bytes: &[u8]) -> Vec<PathBuf> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| url::Url::parse(line).ok())
        .filter(|uri| uri.scheme() == "file")
        .filter_map(|uri| uri.to_file_path().ok())
        .collect()
}

pub(crate) fn parse_text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
}

fn encode_png(image: &ClipboardImage) -> Result<Vec<u8>, ClipboardError> {
    let width = u32::try_from(image.width()).map_err(|_| ClipboardError::InvalidImage)?;
    let height = u32::try_from(image.height()).map_err(|_| ClipboardError::InvalidImage)?;
    let mut out = Vec::new();
    image::ImageEncoder::write_image(
        image::codecs::png::PngEncoder::new(&mut out),
        image.rgba(),
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|error| ClipboardError::Os(format!("encoding the clipboard image as PNG: {error}")))?;
    Ok(out)
}

const MAX_IMAGE_DIM: u32 = 8192;
const MAX_IMAGE_PIXELS: u64 = 64 * 1024 * 1024;

pub(crate) fn decode_png(bytes: &[u8]) -> Result<ClipboardImage, ClipboardError> {
    use image::ImageDecoder;

    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIM);
    limits.max_image_height = Some(MAX_IMAGE_DIM);
    limits.max_alloc = Some(MAX_IMAGE_PIXELS * 4);
    let decoded =
        image::codecs::png::PngDecoder::with_limits(std::io::Cursor::new(bytes), limits.clone())
            .and_then(|mut png| {
                limits.reserve(png.total_bytes())?;
                png.set_limits(limits)?;
                image::DynamicImage::from_decoder(png)
            })
            .map_err(|error| ClipboardError::Os(format!("decoding the clipboard PNG: {error}")))?
            .into_rgba8();
    let (width, height) = decoded.dimensions();
    if width > MAX_IMAGE_DIM
        || height > MAX_IMAGE_DIM
        || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS
    {
        return Err(ClipboardError::InvalidImage);
    }
    ClipboardImage::new(width as usize, height as usize, decoded.into_raw())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xedb8_8320 & mask);
            }
        }
        !crc
    }

    fn png_header_only(width: u32, height: u32, bit_depth: u8) -> Vec<u8> {
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let mut ihdr = Vec::with_capacity(17);
        ihdr.extend_from_slice(b"IHDR");
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[bit_depth, 6, 0, 0, 0]); // RGBA
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(&ihdr);
        png.extend_from_slice(&crc32(&ihdr).to_be_bytes());
        let idat = b"IDAT\x00";
        png.extend_from_slice(&1u32.to_be_bytes());
        png.extend_from_slice(idat);
        png.extend_from_slice(&crc32(idat).to_be_bytes());
        let iend = b"IEND";
        png.extend_from_slice(&0u32.to_be_bytes());
        png.extend_from_slice(iend);
        png.extend_from_slice(&crc32(iend).to_be_bytes());
        png
    }

    #[test]
    fn decode_png_round_trips_valid_image() {
        let image = ClipboardImage::new(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 128]).unwrap();
        let encoded = encode_png(&image).unwrap();
        let decoded = decode_png(&encoded).unwrap();
        assert_eq!(decoded, image);
    }

    #[test]
    fn decode_png_rejects_oversized_dimensions() {
        let wide = png_header_only(MAX_IMAGE_DIM + 1, 1, 8);
        let wide_err = decode_png(&wide).unwrap_err();
        assert!(
            matches!(wide_err, ClipboardError::Os(ref msg) if msg.contains("limit") || msg.contains("dimensions") || msg.contains("Memory")),
            "expected limit error for oversized width, got {wide_err:?}"
        );

        let tall = png_header_only(1, MAX_IMAGE_DIM + 1, 8);
        let tall_err = decode_png(&tall).unwrap_err();
        assert!(
            matches!(tall_err, ClipboardError::Os(ref msg) if msg.contains("limit") || msg.contains("dimensions") || msg.contains("Memory")),
            "expected limit error for oversized height, got {tall_err:?}"
        );
    }

    #[test]
    fn decode_png_rejects_oversized_allocation() {
        let huge_16bit = png_header_only(MAX_IMAGE_DIM, MAX_IMAGE_DIM, 16);
        let err = decode_png(&huge_16bit).unwrap_err();
        assert!(
            matches!(err, ClipboardError::Os(ref msg) if msg.contains("limit") || msg.contains("Memory")),
            "expected allocation limit error for 16-bit 8192x8192 PNG, got {err:?}"
        );
    }
}
