use aqua_shell::services::{Clipboard, ClipboardError, ClipboardImage};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ProtocolObject};
use objc2::{AnyThread, ClassType};
use objc2_app_kit::{
    NSBitmapFormat, NSBitmapImageFileType, NSBitmapImageRep, NSCalibratedRGBColorSpace,
    NSColorSpace, NSGraphicsContext, NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeString,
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

const MAX_IMAGE_DIM: u32 = 8192;
const MAX_IMAGE_PIXELS: u64 = 64 * 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = MAX_IMAGE_PIXELS * 4;
const MAX_ENCODED_IMAGE_BYTES: usize = (MAX_IMAGE_BYTES as usize) + 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BitmapLayout {
    width: usize,
    height: usize,
    width_isize: isize,
    height_isize: isize,
    bytes_per_row: isize,
    total_bytes: usize,
}

fn checked_bitmap_layout(
    width: isize,
    height: isize,
    bits_per_pixel: isize,
) -> Result<BitmapLayout, ClipboardError> {
    let width_u32 = u32::try_from(width).map_err(|_| ClipboardError::InvalidImage)?;
    let height_u32 = u32::try_from(height).map_err(|_| ClipboardError::InvalidImage)?;
    if width_u32 == 0 || height_u32 == 0 || width_u32 > MAX_IMAGE_DIM || height_u32 > MAX_IMAGE_DIM
    {
        return Err(ClipboardError::InvalidImage);
    }
    let pixels = u64::from(width_u32)
        .checked_mul(u64::from(height_u32))
        .ok_or(ClipboardError::InvalidImage)?;
    if pixels > MAX_IMAGE_PIXELS {
        return Err(ClipboardError::InvalidImage);
    }
    if bits_per_pixel < 0 {
        return Err(ClipboardError::InvalidImage);
    }
    if bits_per_pixel > 0 {
        let source_bytes = pixels
            .checked_mul(bits_per_pixel as u64)
            .map(|bits| bits.div_ceil(8))
            .ok_or(ClipboardError::InvalidImage)?;
        if source_bytes > MAX_IMAGE_BYTES {
            return Err(ClipboardError::InvalidImage);
        }
    }
    let width_usize = usize::try_from(width_u32).map_err(|_| ClipboardError::InvalidImage)?;
    let height_usize = usize::try_from(height_u32).map_err(|_| ClipboardError::InvalidImage)?;
    let bytes_per_row_usize = width_usize
        .checked_mul(4)
        .ok_or(ClipboardError::InvalidImage)?;
    let total_bytes = bytes_per_row_usize
        .checked_mul(height_usize)
        .ok_or(ClipboardError::InvalidImage)?;
    if total_bytes as u64 > MAX_IMAGE_BYTES {
        return Err(ClipboardError::InvalidImage);
    }
    let width_isize = isize::try_from(width_usize).map_err(|_| ClipboardError::InvalidImage)?;
    let height_isize = isize::try_from(height_usize).map_err(|_| ClipboardError::InvalidImage)?;
    let bytes_per_row =
        isize::try_from(bytes_per_row_usize).map_err(|_| ClipboardError::InvalidImage)?;
    Ok(BitmapLayout {
        width: width_usize,
        height: height_usize,
        width_isize,
        height_isize,
        bytes_per_row,
        total_bytes,
    })
}

fn decode_png(bytes: &[u8]) -> Result<ClipboardImage, ClipboardError> {
    use image::ImageDecoder;

    if bytes.len() > MAX_ENCODED_IMAGE_BYTES {
        return Err(ClipboardError::InvalidImage);
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIM);
    limits.max_image_height = Some(MAX_IMAGE_DIM);
    limits.max_alloc = Some(MAX_IMAGE_BYTES);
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
    if width == 0
        || height == 0
        || width > MAX_IMAGE_DIM
        || height > MAX_IMAGE_DIM
        || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS
    {
        return Err(ClipboardError::InvalidImage);
    }
    ClipboardImage::new(width as usize, height as usize, decoded.into_raw())
}

fn decode_png_data(data: &NSData) -> Result<ClipboardImage, ClipboardError> {
    if data.len() > MAX_ENCODED_IMAGE_BYTES {
        return Err(ClipboardError::InvalidImage);
    }
    decode_png(&data.to_vec())
}

fn decode_bitmap(data: &NSData) -> Result<ClipboardImage, ClipboardError> {
    if data.len() > MAX_ENCODED_IMAGE_BYTES {
        return Err(ClipboardError::InvalidImage);
    }
    let rep = NSBitmapImageRep::imageRepWithData(data)
        .ok_or_else(|| ClipboardError::Os("the pasteboard image does not decode".into()))?;
    let layout = checked_bitmap_layout(rep.pixelsWide(), rep.pixelsHigh(), rep.bitsPerPixel())?;
    let target = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            layout.width_isize,
            layout.height_isize,
            8,
            4,
            true,
            false,
            NSCalibratedRGBColorSpace,
            NSBitmapFormat::empty(),
            layout.bytes_per_row,
            32,
        )
    }
    .ok_or_else(|| ClipboardError::Os("failed to allocate target bitmap rep".into()))?;
    let target = target
        .bitmapImageRepByRetaggingWithColorSpace(&NSColorSpace::sRGBColorSpace())
        .ok_or_else(|| ClipboardError::Os("failed to set the pasteboard bitmap to sRGB".into()))?;
    let plane = target.bitmapData();
    if plane.is_null() || target.bytesPerRow() != layout.bytes_per_row {
        return Err(ClipboardError::InvalidImage);
    }
    unsafe { plane.write_bytes(0, layout.total_bytes) };
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&target)
        .ok_or_else(|| ClipboardError::Os("failed to create graphics context".into()))?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));
    let drawn = rep.drawInRect(NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(layout.width as f64, layout.height as f64),
    ));
    NSGraphicsContext::restoreGraphicsState_class();
    if !drawn {
        return Err(ClipboardError::Os(
            "failed to draw the pasteboard bitmap".into(),
        ));
    }
    drop(context);
    let mut out = unsafe { std::slice::from_raw_parts(plane, layout.total_bytes) }.to_vec();
    for pixel in out.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        if alpha != 0 && alpha != 255 {
            for component in &mut pixel[..3] {
                *component = ((u32::from(*component) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    ClipboardImage::new(layout.width, layout.height, out)
}

fn encode_png(image: &ClipboardImage) -> Result<Vec<u8>, ClipboardError> {
    let width = isize::try_from(image.width()).map_err(|_| ClipboardError::InvalidImage)?;
    let height = isize::try_from(image.height()).map_err(|_| ClipboardError::InvalidImage)?;
    let bytes_per_row = width.checked_mul(4).ok_or(ClipboardError::InvalidImage)?;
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
            bytes_per_row,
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
        match offered {
            None => Ok(None),
            Some(kind) if &*kind == png => board
                .dataForType(png)
                .map(|data| decode_png_data(&data))
                .transpose(),
            Some(_) => board
                .dataForType(tiff)
                .map(|data| decode_bitmap(&data))
                .transpose(),
        }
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

    fn tiff_header_only(width: u32, height: u32, bits_per_sample: u16) -> Vec<u8> {
        const ENTRY_COUNT: u16 = 9;
        let ifd_offset: u32 = 8;
        let bps_offset: u32 = ifd_offset + 2 + u32::from(ENTRY_COUNT) * 12 + 4;
        let strip_offset: u32 = bps_offset + 8;

        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&ifd_offset.to_le_bytes());
        tiff.extend_from_slice(&ENTRY_COUNT.to_le_bytes());

        let mut push_entry = |tag: u16, kind: u16, count: u32, value: u32| {
            tiff.extend_from_slice(&tag.to_le_bytes());
            tiff.extend_from_slice(&kind.to_le_bytes());
            tiff.extend_from_slice(&count.to_le_bytes());
            tiff.extend_from_slice(&value.to_le_bytes());
        };
        push_entry(256, 4, 1, width); // ImageWidth
        push_entry(257, 4, 1, height); // ImageLength
        push_entry(258, 3, 4, bps_offset); // BitsPerSample
        push_entry(259, 3, 1, 1); // Compression = None
        push_entry(262, 3, 1, 2); // PhotometricInterpretation = RGB
        push_entry(273, 4, 1, strip_offset); // StripOffsets
        push_entry(277, 3, 1, 4); // SamplesPerPixel
        push_entry(278, 4, 1, height); // RowsPerStrip
        push_entry(279, 4, 1, 1); // StripByteCounts
        tiff.extend_from_slice(&0u32.to_le_bytes()); // Next IFD offset

        for _ in 0..4 {
            tiff.extend_from_slice(&bits_per_sample.to_le_bytes());
        }
        tiff.push(0);
        tiff
    }

    #[test]
    fn decode_png_round_trips_valid_image() {
        let image = ClipboardImage::new(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 128]).unwrap();
        let mut encoded = Vec::new();
        image::ImageEncoder::write_image(
            image::codecs::png::PngEncoder::new(&mut encoded),
            image.rgba(),
            image.width() as u32,
            image.height() as u32,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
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

    #[test]
    fn checked_bitmap_layout_enforces_limits_and_checked_arithmetic() {
        let max_valid = checked_bitmap_layout(MAX_IMAGE_DIM as isize, MAX_IMAGE_DIM as isize, 32)
            .expect("8192x8192 RGBA8 is within limits");
        assert_eq!(max_valid.width, MAX_IMAGE_DIM as usize);
        assert_eq!(max_valid.height, MAX_IMAGE_DIM as usize);
        assert_eq!(max_valid.total_bytes, MAX_IMAGE_BYTES as usize);

        assert_eq!(
            checked_bitmap_layout(0, 1, 32),
            Err(ClipboardError::InvalidImage)
        );
        assert_eq!(
            checked_bitmap_layout(1, 0, 32),
            Err(ClipboardError::InvalidImage)
        );
        assert_eq!(
            checked_bitmap_layout(-1, 1, 32),
            Err(ClipboardError::InvalidImage)
        );
        assert_eq!(
            checked_bitmap_layout(MAX_IMAGE_DIM as isize + 1, 1, 32),
            Err(ClipboardError::InvalidImage)
        );
        assert_eq!(
            checked_bitmap_layout(1, MAX_IMAGE_DIM as isize + 1, 32),
            Err(ClipboardError::InvalidImage)
        );
        assert_eq!(
            checked_bitmap_layout(isize::MAX, isize::MAX, 32),
            Err(ClipboardError::InvalidImage)
        );
        assert_eq!(
            checked_bitmap_layout(MAX_IMAGE_DIM as isize, MAX_IMAGE_DIM as isize, 64),
            Err(ClipboardError::InvalidImage)
        );
        assert_eq!(
            checked_bitmap_layout(16, 16, -8),
            Err(ClipboardError::InvalidImage)
        );
    }

    #[test]
    fn decode_bitmap_rejects_oversized_tiff() {
        let wide = tiff_header_only(MAX_IMAGE_DIM + 1, 1, 8);
        let wide_err = decode_bitmap(&NSData::with_bytes(&wide)).unwrap_err();
        assert!(
            matches!(
                wide_err,
                ClipboardError::InvalidImage | ClipboardError::Os(_)
            ),
            "expected error for oversized TIFF width, got {wide_err:?}"
        );

        let tall = tiff_header_only(1, MAX_IMAGE_DIM + 1, 8);
        let tall_err = decode_bitmap(&NSData::with_bytes(&tall)).unwrap_err();
        assert!(
            matches!(
                tall_err,
                ClipboardError::InvalidImage | ClipboardError::Os(_)
            ),
            "expected error for oversized TIFF height, got {tall_err:?}"
        );

        let huge_16bit = tiff_header_only(MAX_IMAGE_DIM, MAX_IMAGE_DIM, 16);
        let bpp_err = decode_bitmap(&NSData::with_bytes(&huge_16bit)).unwrap_err();
        assert!(
            matches!(
                bpp_err,
                ClipboardError::InvalidImage | ClipboardError::Os(_)
            ),
            "expected error for 16-bit 8192x8192 TIFF, got {bpp_err:?}"
        );
    }
}
