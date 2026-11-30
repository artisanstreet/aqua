use std::collections::HashMap;
use std::ptr::{self, NonNull};

use objc2_core_foundation::{CFArray, CFData, CFRetained, CGPoint};
use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext};
use objc2_core_text::{
    CTFont, CTFontDescriptor, CTFontManagerCreateFontDescriptorsFromData, CTFontOrientation,
};

use super::{MonitorTextParams, NativeBitmap, NativeGlyph, NativeRasterRequest};
use crate::FaceBytes;

pub struct Impl {
    faces: HashMap<(usize, u32), (FaceBytes, CFRetained<CTFontDescriptor>)>,
    gray: CFRetained<CGColorSpace>,
}

impl Impl {
    pub fn new() -> Option<Self> {
        Some(Self {
            faces: HashMap::new(),
            gray: CGColorSpace::new_device_gray()?,
        })
    }

    pub fn monitor_params(&self) -> MonitorTextParams {
        MonitorTextParams::default()
    }

    pub fn rasterize(&mut self, req: &NativeRasterRequest<'_>) -> Option<NativeGlyph> {
        let key = (req.face.bytes().as_ptr() as usize, req.face.index());
        let desc = match self.faces.entry(key) {
            std::collections::hash_map::Entry::Occupied(entry) => &entry.into_mut().1,
            std::collections::hash_map::Entry::Vacant(entry) => {
                let data = CFData::from_bytes(req.face.bytes());
                let descriptors = unsafe { CTFontManagerCreateFontDescriptorsFromData(&data) };
                let descriptors =
                    unsafe { CFRetained::cast_unchecked::<CFArray<CTFontDescriptor>>(descriptors) };
                &entry
                    .insert((req.face.clone(), descriptors.get(key.1 as usize)?))
                    .1
            }
        };
        let font =
            unsafe { CTFont::with_font_descriptor(desc, f64::from(req.size_px), ptr::null()) };
        let glyph = NonNull::from(&req.glyph_id);
        let bounds = unsafe {
            font.bounding_rects_for_glyphs(CTFontOrientation::Horizontal, glyph, ptr::null_mut(), 1)
        };
        if bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
            return None;
        }
        let x = f64::from(req.subpixel_x);
        let left = (bounds.origin.x + x).floor() as i32 - 1;
        let bottom = bounds.origin.y.floor() as i32 - 1;
        let right = (bounds.origin.x + bounds.size.width + x).ceil() as i32 + 1;
        let top = (bounds.origin.y + bounds.size.height).ceil() as i32 + 1;
        let width = usize::try_from(right.checked_sub(left)?).ok()?;
        let height = usize::try_from(top.checked_sub(bottom)?).ok()?;
        let mut data = vec![0; width.checked_mul(height)?];
        let context = unsafe {
            CGBitmapContextCreate(
                data.as_mut_ptr().cast(),
                width,
                height,
                8,
                width,
                Some(&self.gray),
                0,
            )
        }?;
        CGContext::set_gray_fill_color(Some(&context), 1.0, 1.0);
        let position = CGPoint::new(x - f64::from(left), -f64::from(bottom));
        unsafe {
            font.draw_glyphs(glyph, NonNull::from(&position), 1, &context);
        }
        drop(context);
        Some(NativeGlyph::Gray(NativeBitmap {
            left,
            top,
            width: width as u32,
            height: height as u32,
            data,
        }))
    }
}
