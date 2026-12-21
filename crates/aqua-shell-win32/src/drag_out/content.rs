use aqua_shell::services::ClipboardImage;
use std::path::PathBuf;

#[cfg(windows)]
const DROPFILES_BYTES: u32 = 20;
const DIB_HEADER_BYTES: u32 = 40;
const MAX_STEM_UNITS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DragContentError {
    #[error("a file drag needs at least one file")]
    NoFiles,
    #[error("{path} is not an absolute path, so other programs cannot open it", path = path.display())]
    RelativePath { path: PathBuf },
    #[error("a text drag needs some text")]
    NoText,
    #[error("the dragged image could not be encoded as PNG: {reason}")]
    Png { reason: String },
    #[error("the dragged image is {width}x{height}, more than a bitmap can hold")]
    ImageTooLarge { width: usize, height: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DragImage {
    pixels: ClipboardImage,
    file_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DragContent {
    Files(Vec<PathBuf>),
    Text(String),
    Image(DragImage),
}

impl DragImage {
    pub fn file_name(&self) -> &str {
        &self.file_name
    }

    pub fn png(&self) -> Result<Vec<u8>, DragContentError> {
        use image::ImageEncoder;
        let (width, height) = self.dimensions()?;
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(
                self.pixels.rgba(),
                width,
                height,
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|error| DragContentError::Png {
                reason: error.to_string(),
            })?;
        Ok(bytes)
    }

    pub fn bitmap_over_white(&self) -> Result<Vec<u8>, DragContentError> {
        let (width, height) = self.dimensions()?;
        let row = self.pixels.width() * 4;
        let size = (row * self.pixels.height()) as u32;
        let header = [
            DIB_HEADER_BYTES,
            width,
            height,
            1 | (32 << 16),
            0,
            size,
            0,
            0,
            0,
            0,
        ];
        let over_white = |channel: u8, alpha: u8| {
            let alpha = u32::from(alpha);
            ((u32::from(channel) * alpha + 255 * (255 - alpha) + 127) / 255) as u8
        };
        Ok(header
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .chain(
                self.pixels
                    .rgba()
                    .chunks_exact(row)
                    .rev()
                    .flat_map(|line| line.as_chunks::<4>().0)
                    .flat_map(|&[r, g, b, a]| {
                        [over_white(b, a), over_white(g, a), over_white(r, a), 255]
                    }),
            )
            .collect())
    }

    fn dimensions(&self) -> Result<(u32, u32), DragContentError> {
        let (width, height) = (self.pixels.width(), self.pixels.height());
        let bytes = width.checked_mul(height).and_then(|p| p.checked_mul(4));
        match bytes.is_some_and(|bytes| i32::try_from(bytes).is_ok()) {
            true => Ok((width as u32, height as u32)),
            false => Err(DragContentError::ImageTooLarge { width, height }),
        }
    }
}

fn reserved_device(stem: &str) -> bool {
    let base = stem.split_once('.').map_or(stem, |(base, _)| base);
    let base = base.trim_end_matches(' ').to_ascii_uppercase();
    let port = base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"));
    matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || matches!(
            port,
            Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        )
}

fn safe_file_name(name: &str) -> String {
    let name = name.trim_end_matches([' ', '.']);
    let stem = match name.rsplit_once('.') {
        Some((stem, extension)) if extension.eq_ignore_ascii_case("png") => stem,
        _ => name,
    };
    let mut units = 0;
    let cleaned: String = stem
        .trim_start_matches([' ', '.'])
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .take_while(|c| {
            units += c.len_utf16();
            units <= MAX_STEM_UNITS
        })
        .collect();
    match cleaned.trim_end_matches([' ', '.']) {
        "" => String::from("image.png"),
        stem if reserved_device(stem) => format!("_{stem}.png"),
        stem => format!("{stem}.png"),
    }
}

impl DragContent {
    pub fn files(paths: Vec<PathBuf>) -> Result<Self, DragContentError> {
        match paths.iter().find(|path| !path.is_absolute()) {
            Some(path) => Err(DragContentError::RelativePath { path: path.clone() }),
            None if paths.is_empty() => Err(DragContentError::NoFiles),
            None => Ok(Self::Files(paths)),
        }
    }

    pub fn text(text: impl Into<String>) -> Result<Self, DragContentError> {
        match text.into() {
            text if text.is_empty() => Err(DragContentError::NoText),
            text => Ok(Self::Text(text)),
        }
    }

    pub fn image(pixels: ClipboardImage, name: &str) -> Self {
        Self::Image(DragImage {
            pixels,
            file_name: safe_file_name(name),
        })
    }
}

#[cfg(windows)]
pub(crate) fn file_list(paths: impl IntoIterator<Item = Vec<u16>>) -> Vec<u8> {
    let header = [DROPFILES_BYTES, 0, 0, 0, 1];
    let names = paths
        .into_iter()
        .flat_map(|path| path.into_iter().chain(std::iter::once(0)))
        .chain(std::iter::once(0));
    header
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .chain(names.flat_map(u16::to_le_bytes))
        .collect()
}
