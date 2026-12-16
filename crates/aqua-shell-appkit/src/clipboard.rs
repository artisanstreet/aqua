use aqua_shell::services::{Clipboard, ClipboardError, ClipboardImage};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ProtocolObject};
use objc2::{AnyThread, ClassType};
use objc2_app_kit::{
    NSBitmapFormat, NSBitmapImageFileType, NSBitmapImageRep, NSCalibratedRGBColorSpace,
    NSGraphicsContext, NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeString,
    NSPasteboardTypeTIFF, NSPasteboardURLReadingFileURLsOnlyKey, NSPasteboardWriting,
};
use objc2_foundation::{
    NSArray, NSData, NSDictionary, NSNumber, NSPoint, NSRect, NSSize, NSString, NSURL,
};
use std::path::{Path, PathBuf};

pub const PASTEBOARD_VARIABLE: &str = "AQUA_MAC_PASTEBOARD";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasteboardName {
    General,
    Named(String),
}

impl PasteboardName {
    pub fn from_environment() -> PasteboardName {
        match std::env::var(PASTEBOARD_VARIABLE) {
            Ok(name) if !name.is_empty() => PasteboardName::Named(name),
            _ => PasteboardName::General,
        }
    }
}

fn open(name: &PasteboardName) -> Retained<NSPasteboard> {
    match name {
        PasteboardName::General => NSPasteboard::generalPasteboard(),
        PasteboardName::Named(name) => NSPasteboard::pasteboardWithName(&NSString::from_str(name)),
    }
}

pub(crate) fn file_paths(board: &NSPasteboard) -> Vec<PathBuf> {
    let classes = NSArray::<AnyClass>::from_slice(&[NSURL::class()]);
    let yes = NSNumber::new_bool(true);
    let options = NSDictionary::<_, AnyObject>::from_slices(
        &[unsafe { NSPasteboardURLReadingFileURLsOnlyKey }],
        &[&*yes as &AnyObject],
    );
    let objects = unsafe { board.readObjectsForClasses_options(&classes, Some(&options)) };
    match objects {
        None => Vec::new(),
        Some(objects) => objects
            .iter()
            .filter_map(|object| {
                object
                    .downcast_ref::<NSURL>()
                    .and_then(|url| url.path())
                    .map(|path| PathBuf::from(path.to_string()))
            })
            .collect(),
    }
}

fn os(step: &str) -> ClipboardError {
    ClipboardError::Os(format!("NSPasteboard refused to {step}"))
}

fn decode_bitmap(data: &NSData) -> Result<ClipboardImage, ClipboardError> {
    let rep = NSBitmapImageRep::imageRepWithData(data)
        .ok_or_else(|| ClipboardError::Os("the pasteboard image does not decode".into()))?;
    let width = usize::try_from(rep.pixelsWide()).unwrap_or(0);
    let height = usize::try_from(rep.pixelsHigh()).unwrap_or(0);
    if width == 0 || height == 0 {
        return Err(ClipboardError::Os("the pasteboard image is empty".into()));
    }
    let mut out = vec![0u8; width * height * 4];
    let mut plane = out.as_mut_ptr();
    let target = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            &mut plane,
            width as isize,
            height as isize,
            8,
            4,
            true,
            false,
            NSCalibratedRGBColorSpace,
            NSBitmapFormat::AlphaNonpremultiplied,
            (width * 4) as isize,
            32,
        )
    }
    .ok_or_else(|| ClipboardError::Os("failed to allocate target bitmap rep".into()))?;
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&target)
        .ok_or_else(|| ClipboardError::Os("failed to create graphics context".into()))?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));
    rep.drawInRect(NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(width as f64, height as f64),
    ));
    NSGraphicsContext::restoreGraphicsState_class();
    ClipboardImage::new(width, height, out)
}

fn encode_png(image: &ClipboardImage) -> Result<Vec<u8>, ClipboardError> {
    let width = image.width() as isize;
    let height = image.height() as isize;
    let mut rgba = image.rgba().to_vec();
    let mut plane = rgba.as_mut_ptr();
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            &mut plane,
            width,
            height,
            8,
            4,
            true,
            false,
            NSCalibratedRGBColorSpace,
            NSBitmapFormat::AlphaNonpremultiplied,
            width * 4,
            32,
        )
    }
    .ok_or_else(|| ClipboardError::Os("failed to build bitmap rep for PNG".into()))?;
    let png = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .ok_or_else(|| ClipboardError::Os("the image does not encode as PNG".into()))?;
    Ok(png.to_vec())
}

pub struct SystemClipboard {
    name: PasteboardName,
    board: Option<Retained<NSPasteboard>>,
}

impl SystemClipboard {
    pub fn open(name: &PasteboardName) -> SystemClipboard {
        SystemClipboard {
            name: name.clone(),
            board: None,
        }
    }

    fn board(&mut self) -> &NSPasteboard {
        let name = &self.name;
        self.board.get_or_insert_with(|| open(name))
    }

    fn replace(&mut self) {
        self.board().clearContents();
    }
}

impl Clipboard for SystemClipboard {
    fn get_text(&mut self) -> Result<Option<String>, ClipboardError> {
        Ok(self
            .board()
            .stringForType(unsafe { NSPasteboardTypeString })
            .map(|text| text.to_string()))
    }

    fn set_text(&mut self, text: String) -> Result<(), ClipboardError> {
        self.replace();
        self.board()
            .setString_forType(&NSString::from_str(&text), unsafe {
                NSPasteboardTypeString
            })
            .then_some(())
            .ok_or_else(|| os("take the text"))
    }

    fn clear(&mut self) -> Result<(), ClipboardError> {
        self.replace();
        Ok(())
    }

    fn get_image(&mut self) -> Result<Option<ClipboardImage>, ClipboardError> {
        let png = unsafe { NSPasteboardTypePNG };
        let tiff = unsafe { NSPasteboardTypeTIFF };
        let board = self.board();
        let offered = board.availableTypeFromArray(&NSArray::from_slice(&[png, tiff]));
        let data = match offered {
            None => return Ok(None),
            Some(kind) if &*kind == png => board.dataForType(png),
            Some(_) => board.dataForType(tiff),
        };
        data.map(|data| decode_bitmap(&data)).transpose()
    }

    fn set_image(&mut self, image: ClipboardImage) -> Result<(), ClipboardError> {
        let png = encode_png(&image)?;
        self.replace();
        self.board()
            .setData_forType(Some(&NSData::with_bytes(&png)), unsafe {
                NSPasteboardTypePNG
            })
            .then_some(())
            .ok_or_else(|| os("take the PNG"))
    }

    fn get_files(&mut self) -> Result<Option<Vec<PathBuf>>, ClipboardError> {
        let paths = file_paths(self.board());
        Ok((!paths.is_empty()).then_some(paths))
    }

    fn set_files(&mut self, files: Vec<PathBuf>) -> Result<(), ClipboardError> {
        self.replace();
        if files.is_empty() {
            return Ok(());
        }
        let urls: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = files
            .iter()
            .map(|path| ProtocolObject::from_retained(file_url(path)))
            .collect();
        self.board()
            .writeObjects(&NSArray::from_retained_slice(&urls))
            .then_some(())
            .ok_or_else(|| os("take the file URLs"))
    }
}

fn file_url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}
