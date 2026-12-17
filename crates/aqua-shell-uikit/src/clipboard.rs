use std::io::Cursor;
use std::path::PathBuf;

use aqua_shell::services::{Clipboard, ClipboardError, ClipboardImage};
use objc2_foundation::{ns_string, NSArray, NSData, NSString, NSURL};
use objc2_ui_kit::UIPasteboard;

pub struct SystemClipboard;

pub(crate) fn can_paste() -> bool {
    let board = UIPasteboard::generalPasteboard();
    unsafe { board.hasStrings() || board.hasImages() || board.hasURLs() }
}

fn failed(step: &str, reason: impl std::fmt::Display) -> ClipboardError {
    ClipboardError::Os(format!("UIPasteboard could not {step}: {reason}"))
}

fn decode(png: &NSData) -> Result<ClipboardImage, ClipboardError> {
    let image = image::load_from_memory_with_format(&png.to_vec(), image::ImageFormat::Png)
        .map_err(|error| failed("give a readable image", error))?
        .into_rgba8();
    let (width, height) = image.dimensions();
    ClipboardImage::new(width as usize, height as usize, image.into_raw())
}

fn encode(image: &ClipboardImage) -> Result<Vec<u8>, ClipboardError> {
    let side = |length: usize| {
        u32::try_from(length).map_err(|error| failed("take an image this large", error))
    };
    let pixels = image::RgbaImage::from_raw(
        side(image.width())?,
        side(image.height())?,
        image.rgba().to_vec(),
    )
    .expect("invariant: a ClipboardImage holds width × height RGBA pixels");
    let mut png = Cursor::new(Vec::new());
    pixels
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|error| failed("encode the image", error))?;
    Ok(png.into_inner())
}

impl Clipboard for SystemClipboard {
    fn get_text(&mut self) -> Result<Option<String>, ClipboardError> {
        Ok(unsafe { UIPasteboard::generalPasteboard().string() }.map(|text| text.to_string()))
    }

    fn set_text(&mut self, text: String) -> Result<(), ClipboardError> {
        unsafe { UIPasteboard::generalPasteboard().setString(Some(&NSString::from_str(&text))) };
        Ok(())
    }

    fn clear(&mut self) -> Result<(), ClipboardError> {
        unsafe { UIPasteboard::generalPasteboard().setItems(&NSArray::new()) };
        Ok(())
    }

    fn get_image(&mut self) -> Result<Option<ClipboardImage>, ClipboardError> {
        let board = UIPasteboard::generalPasteboard();
        if !unsafe { board.hasImages() } {
            return Ok(None);
        }
        let Some(image) = (unsafe { board.image() }) else {
            return Ok(None);
        };
        let png = image
            .png_representation()
            .ok_or_else(|| failed("give the image as a PNG", "it has no bitmap"))?;
        decode(&png).map(Some)
    }

    fn set_image(&mut self, image: ClipboardImage) -> Result<(), ClipboardError> {
        let png = encode(&image)?;
        UIPasteboard::generalPasteboard()
            .setData_forPasteboardType(&NSData::with_bytes(&png), ns_string!("public.png"));
        Ok(())
    }

    fn get_files(&mut self) -> Result<Option<Vec<PathBuf>>, ClipboardError> {
        let board = UIPasteboard::generalPasteboard();
        if !unsafe { board.hasURLs() } {
            return Ok(None);
        }
        let paths: Vec<PathBuf> = unsafe { board.URLs() }
            .map(|urls| urls.iter().filter_map(|url| url.to_file_path()).collect())
            .unwrap_or_default();
        Ok((!paths.is_empty()).then_some(paths))
    }

    fn set_files(&mut self, files: Vec<PathBuf>) -> Result<(), ClipboardError> {
        let urls = files
            .iter()
            .map(|path| {
                NSURL::from_file_path(path)
                    .ok_or_else(|| failed("take the file", "its path is not a file URL"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        unsafe {
            UIPasteboard::generalPasteboard().setURLs(Some(&NSArray::from_retained_slice(&urls)));
        }
        Ok(())
    }
}
