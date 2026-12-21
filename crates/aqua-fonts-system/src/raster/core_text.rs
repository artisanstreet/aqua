use std::collections::HashMap;
use std::ptr::{self, NonNull};

use objc2_core_foundation::{CFArray, CFData, CFNumber, CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    kCGColorSpaceSRGB, CGBitmapContextCreate, CGColor, CGColorSpace, CGContext, CGImageAlphaInfo,
};
use objc2_core_text::{
    CTFont, CTFontDescriptor, CTFontManagerCreateFontDescriptorsFromData, CTFontOrientation,
};

use super::{
    DesktopText, Ink, NativeBitmap, NativeGlyph, NativeRasterRequest, Smoothing, TextBlend,
    Variation,
};
use crate::FaceBytes;

const SMOOTHING_BANDS: [(u8, u8); 5] = [(0, 99), (100, 164), (165, 207), (208, 240), (241, 255)];

fn ink_grey(ink: Ink) -> f64 {
    let (first, last) = match ink {
        Ink::Any => SMOOTHING_BANDS[SMOOTHING_BANDS.len() - 1],
        Ink::Band(band) => *SMOOTHING_BANDS
            .get(usize::from(band))
            .expect("invariant: ink bands come from Impl::ink"),
    };
    (f64::from(first) + f64::from(last)) / 2.0 / 255.0
}

type FaceKey = (usize, u32);

type VariedKey = (FaceKey, Vec<([u8; 4], u32)>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edges {
    Aliased,
    Antialiased,
    Smoothed,
}

impl Edges {
    fn on_desktop(desktop: DesktopText) -> Self {
        match desktop.smoothing {
            Some(Smoothing::Aliased) => Self::Aliased,
            Some(Smoothing::Grayscale) => Self::Antialiased,
            Some(Smoothing::Subpixel(_)) | None => Self::Smoothed,
        }
    }

    fn antialias(self) -> bool {
        !matches!(self, Self::Aliased)
    }

    fn smooth(self) -> bool {
        matches!(self, Self::Smoothed)
    }
}

pub struct Impl {
    faces: HashMap<FaceKey, (FaceBytes, CFRetained<CTFontDescriptor>)>,
    varied: HashMap<VariedKey, CFRetained<CTFontDescriptor>>,
    plain_fonts: HashMap<(FaceKey, u32), CFRetained<CTFont>>,
    srgb: CFRetained<CGColorSpace>,
    black: CFRetained<CGColor>,
    white: CFRetained<CGColor>,
    band_colors: [CFRetained<CGColor>; 5],
    edges: Edges,
}

impl Impl {
    pub fn new() -> Option<Self> {
        let band_colors = std::array::from_fn(|index| {
            let level = ink_grey(Ink::Band(index as u8));
            CGColor::new_srgb(level, level, level, 1.0)
        });
        Some(Self {
            faces: HashMap::new(),
            varied: HashMap::new(),
            plain_fonts: HashMap::new(),
            srgb: CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?,
            black: CGColor::new_srgb(0.0, 0.0, 0.0, 1.0),
            white: CGColor::new_srgb(1.0, 1.0, 1.0, 1.0),
            band_colors,
            edges: Edges::Smoothed,
        })
    }

    pub fn blend(&self) -> TextBlend {
        TextBlend::InkMatched
    }

    pub fn follow_desktop(&mut self, desktop: DesktopText) -> bool {
        let edges = Edges::on_desktop(desktop);
        let changed = edges != self.edges;
        self.edges = edges;
        changed
    }

    pub fn ink(&self, luminance: f32) -> Ink {
        let level = (luminance.clamp(0.0, 1.0) * 255.0).round() as u8;
        let band = SMOOTHING_BANDS
            .iter()
            .take_while(|(_, last)| level > *last)
            .count();
        Ink::Band(u8::try_from(band).expect("invariant: five smoothing bands"))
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
        let font = match req.variations {
            [] => {
                let font_key = (key, req.size_px.to_bits());
                self.plain_fonts
                    .entry(font_key)
                    .or_insert_with(|| unsafe {
                        CTFont::with_font_descriptor(desc, f64::from(req.size_px), ptr::null())
                    })
                    .clone()
            }
            variations => {
                let desc = self
                    .varied
                    .entry((key, variation_key(variations)))
                    .or_insert_with(|| vary(desc, variations));
                unsafe { CTFont::with_font_descriptor(desc, f64::from(req.size_px), ptr::null()) }
            }
        };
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
        let ink = ink_grey(req.ink);
        let paper = match ink > 0.5 {
            true => 0.0,
            false => 1.0,
        };
        let mut pixels = vec![0u8; width.checked_mul(height)?.checked_mul(4)?];
        let context = unsafe {
            CGBitmapContextCreate(
                pixels.as_mut_ptr().cast(),
                width,
                height,
                8,
                width * 4,
                Some(&self.srgb),
                CGImageAlphaInfo::NoneSkipLast.0,
            )
        }?;
        let paper_color = match ink > 0.5 {
            true => &self.black,
            false => &self.white,
        };
        let ink_color = match req.ink {
            Ink::Any => &self.band_colors[self.band_colors.len() - 1],
            Ink::Band(band) => &self.band_colors[usize::from(band)],
        };
        CGContext::set_fill_color_with_color(Some(&context), Some(paper_color));
        CGContext::fill_rect(
            Some(&context),
            CGRect::new(CGPoint::ZERO, CGSize::new(width as f64, height as f64)),
        );
        CGContext::set_should_antialias(Some(&context), self.edges.antialias());
        CGContext::set_allows_font_smoothing(Some(&context), self.edges.smooth());
        CGContext::set_should_smooth_fonts(Some(&context), self.edges.smooth());
        CGContext::set_fill_color_with_color(Some(&context), Some(ink_color));
        let position = CGPoint::new(x - f64::from(left), -f64::from(bottom));
        unsafe {
            font.draw_glyphs(glyph, NonNull::from(&position), 1, &context);
        }
        drop(context);
        let data = coverage_in_ink(&pixels, ink, paper);
        Some(NativeGlyph::Gray(NativeBitmap {
            left,
            top,
            width: width as u32,
            height: height as u32,
            data,
        }))
    }
}

fn variation_key(variations: &[Variation]) -> Vec<([u8; 4], u32)> {
    variations
        .iter()
        .map(|variation| (variation.tag, variation.value.to_bits()))
        .collect()
}

fn vary(
    desc: &CFRetained<CTFontDescriptor>,
    variations: &[Variation],
) -> CFRetained<CTFontDescriptor> {
    variations
        .iter()
        .fold(desc.clone(), |varied, variation| unsafe {
            varied.copy_with_variation(
                &CFNumber::new_i64(i64::from(u32::from_be_bytes(variation.tag))),
                f64::from(variation.value),
            )
        })
}

fn coverage_in_ink(pixels: &[u8], ink: f64, paper: f64) -> Vec<u8> {
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| {
            let level = f64::from(pixel[1]) / 255.0;
            (((level - paper) / (ink - paper)).clamp(0.0, 1.0) * 255.0).round() as u8
        })
        .collect()
}
