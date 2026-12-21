#![cfg(target_os = "macos")]

use std::ptr::{self, NonNull};

use aqua_fonts_system::raster::{
    DesktopText, NativeGlyph, NativeRasterRequest, NativeRasterizer, Smoothing, TextBlend,
};
use aqua_fonts_system::{FaceBytes, FontDatabase};
use objc2_core_foundation::{CFArray, CFData, CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    kCGColorSpaceSRGB, CGBitmapContextCreate, CGColor, CGColorSpace, CGContext, CGImageAlphaInfo,
};
use objc2_core_text::{CTFont, CTFontDescriptor, CTFontManagerCreateFontDescriptorsFromData};
use skrifa::{FontRef, MetadataProvider};

const FONT: &str = "/System/Library/Fonts/Supplemental/Arial.ttf";
const TEXT: &str = "Generalwy";
const SIZES: [f32; 2] = [26.0, 30.0];
const TOLERANCE: f64 = 3.0;

struct Pair {
    name: &'static str,
    text: f64,
    background: f64,
}

const PAIRS: [Pair; 6] = [
    Pair {
        name: "white on near black",
        text: 1.0,
        background: 0.035,
    },
    Pair {
        name: "muted grey on near black",
        text: 0.55,
        background: 0.05,
    },
    Pair {
        name: "light grey on dark grey",
        text: 0.85,
        background: 0.13,
    },
    Pair {
        name: "muted grey on near white",
        text: 0.4,
        background: 0.96,
    },
    Pair {
        name: "grey just under a smoothing band on near white",
        text: 0.37,
        background: 0.96,
    },
    Pair {
        name: "near black on white",
        text: 0.1,
        background: 1.0,
    },
];

fn face() -> FaceBytes {
    let mut database = FontDatabase::empty();
    database.load_file(FONT).expect("Arial ships with macOS");
    let id = database.faces().next().expect("Arial has a face").id;
    database.face_bytes(id).expect("Arial bytes")
}

fn glyph_ids(face: &FaceBytes) -> Vec<u16> {
    let font = FontRef::from_index(face.bytes(), face.index()).expect("Arial parses");
    TEXT.chars()
        .map(|character| {
            let glyph = font.charmap().map(character).expect("Arial maps the text");
            u16::try_from(glyph.to_u32()).expect("Arial glyph ids fit u16")
        })
        .collect()
}

fn native_font(face: &FaceBytes, size: f32) -> CFRetained<CTFont> {
    let data = CFData::from_bytes(face.bytes());
    let descriptors = unsafe { CTFontManagerCreateFontDescriptorsFromData(&data) };
    let descriptors =
        unsafe { CFRetained::cast_unchecked::<CFArray<CTFontDescriptor>>(descriptors) };
    let descriptor = descriptors
        .get(face.index() as usize)
        .expect("Arial descriptor");
    unsafe { CTFont::with_font_descriptor(&descriptor, f64::from(size), ptr::null()) }
}

fn drawn_by_core_text(
    font: &CTFont,
    glyph: u16,
    bitmap_left: i32,
    bitmap_top: i32,
    width: usize,
    height: usize,
    pair: &Pair,
    smooth: bool,
) -> Vec<f64> {
    let mut pixels = vec![0u8; width * height * 4];
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })).expect("sRGB space");
    let context = unsafe {
        CGBitmapContextCreate(
            pixels.as_mut_ptr().cast(),
            width,
            height,
            8,
            width * 4,
            Some(&space),
            CGImageAlphaInfo::NoneSkipLast.0,
        )
    }
    .expect("bitmap context");
    let gray = |level: f64| CGColor::new_srgb(level, level, level, 1.0);
    CGContext::set_fill_color_with_color(Some(&context), Some(&gray(pair.background)));
    CGContext::fill_rect(
        Some(&context),
        CGRect::new(CGPoint::ZERO, CGSize::new(width as f64, height as f64)),
    );
    CGContext::set_allows_font_smoothing(Some(&context), smooth);
    CGContext::set_should_smooth_fonts(Some(&context), smooth);
    CGContext::set_fill_color_with_color(Some(&context), Some(&gray(pair.text)));
    let bottom = bitmap_top - height as i32;
    let position = CGPoint::new(-f64::from(bitmap_left), -f64::from(bottom));
    unsafe { font.draw_glyphs(NonNull::from(&glyph), NonNull::from(&position), 1, &context) };
    drop(context);
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| f64::from(pixel[1]))
        .collect()
}

fn blended_by_aqua(coverage: &[u8], pair: &Pair) -> Vec<f64> {
    coverage
        .iter()
        .map(|&alpha| {
            let alpha = f64::from(alpha) / 255.0;
            (pair.text * alpha + pair.background * (1.0 - alpha)) * 255.0
        })
        .collect()
}

fn worst_difference(rasterizer: &mut NativeRasterizer, face: &FaceBytes, smooth: bool) -> f64 {
    let glyphs = glyph_ids(face);
    let mut worst = 0.0f64;
    for size in SIZES {
        let font = native_font(face, size);
        for pair in &PAIRS {
            for &glyph_id in &glyphs {
                let request = NativeRasterRequest {
                    face,
                    glyph_id,
                    size_px: size,
                    subpixel_x: 0.0,
                    prefer_subpixel: true,
                    variations: &[],
                    ink: rasterizer.ink(pair.text as f32),
                };
                let Some(NativeGlyph::Gray(bitmap)) = rasterizer.rasterize(&request) else {
                    panic!("Core Text rasterizes glyph {glyph_id} as a coverage mask");
                };
                let native = drawn_by_core_text(
                    &font,
                    glyph_id,
                    bitmap.left,
                    bitmap.top,
                    bitmap.width as usize,
                    bitmap.height as usize,
                    pair,
                    smooth,
                );
                let aqua = blended_by_aqua(&bitmap.data, pair);
                worst = native
                    .iter()
                    .zip(&aqua)
                    .map(|(a, b)| (a - b).abs())
                    .fold(worst, f64::max);
            }
        }
    }
    worst
}

#[test]
fn turning_font_smoothing_off_draws_text_like_core_text_without_smoothing() {
    let face = face();
    let mut rasterizer = NativeRasterizer::new();
    let unsmoothed = DesktopText {
        smoothing: Some(Smoothing::Grayscale),
        hinting: None,
    };
    assert!(rasterizer.follow_desktop(unsmoothed));
    assert!(!rasterizer.follow_desktop(unsmoothed));
    let worst = worst_difference(&mut rasterizer, &face, false);
    assert!(
        worst <= TOLERANCE,
        "off by {worst:.0} of 255 without smoothing"
    );
    assert!(
        worst_difference(&mut rasterizer, &face, true) > TOLERANCE,
        "smoothed and unsmoothed Core Text are indistinguishable for this text"
    );
    assert!(rasterizer.follow_desktop(DesktopText::default()));
    let worst = worst_difference(&mut rasterizer, &face, true);
    assert!(
        worst <= TOLERANCE,
        "off by {worst:.0} of 255 with smoothing"
    );
}

#[test]
fn text_in_any_grey_on_any_background_matches_core_text() {
    let face = face();
    let glyphs = glyph_ids(&face);
    let mut rasterizer = NativeRasterizer::new();
    assert_eq!(rasterizer.blend(), TextBlend::InkMatched);
    let mut failures = Vec::new();
    for size in SIZES {
        let font = native_font(&face, size);
        for pair in &PAIRS {
            let worst = glyphs
                .iter()
                .map(|&glyph_id| {
                    let request = NativeRasterRequest {
                        face: &face,
                        glyph_id,
                        size_px: size,
                        subpixel_x: 0.0,
                        prefer_subpixel: true,
                        variations: &[],
                        ink: rasterizer.ink(pair.text as f32),
                    };
                    let Some(NativeGlyph::Gray(bitmap)) = rasterizer.rasterize(&request) else {
                        panic!("Core Text rasterizes glyph {glyph_id} as a coverage mask");
                    };
                    let width = bitmap.width as usize;
                    let height = bitmap.height as usize;
                    let native = drawn_by_core_text(
                        &font,
                        glyph_id,
                        bitmap.left,
                        bitmap.top,
                        width,
                        height,
                        pair,
                        true,
                    );
                    let aqua = blended_by_aqua(&bitmap.data, pair);
                    native
                        .iter()
                        .zip(&aqua)
                        .map(|(a, b)| (a - b).abs())
                        .fold(0.0, f64::max)
                })
                .fold(0.0, f64::max);
            if worst > TOLERANCE {
                failures.push(format!("{size} px {}: off by {worst:.0} of 255", pair.name));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "Aqua text differs from Core Text:\n{}",
        failures.join("\n")
    );
}
