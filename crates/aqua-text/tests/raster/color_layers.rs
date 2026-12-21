use aqua_core::Srgba8;
use aqua_fonts_system::testing::{
    ClipBox, ColorPaint, FixtureColor, FixtureFont, FixturePalette, PaletteBackground,
    FOREGROUND_ENTRY,
};
use aqua_media::residency::{Residency, ResidencyConfig};
use aqua_text::raster::{place_glyph, Bitmap, GlyphImage, Palette, RasterKey, Rasterizer};
use aqua_text::residency::GlyphResolver;
use aqua_text::{FontFamily, FontManager, TextLayout, TextStyle};

const BLACK: Srgba8 = Srgba8::new(0, 0, 0, 255);
const WHITE: Srgba8 = Srgba8::new(255, 255, 255, 255);
const BLUE: Srgba8 = Srgba8::new(20, 60, 220, 255);
const RED: [u8; 4] = [200, 30, 30, 255];
const GREEN: [u8; 4] = [30, 200, 30, 255];
const SIZE: f32 = 20.0;

fn palette(background: PaletteBackground, color: [u8; 4]) -> FixturePalette {
    FixturePalette {
        background,
        colors: vec![color],
    }
}

fn glyph(paint: ColorPaint, palettes: Vec<FixturePalette>) -> (FontManager, RasterKey) {
    let mut fonts = FontManager::new_without_system_fonts();
    fonts.load_font_bytes(
        FixtureFont::new("Layered")
            .ascii()
            .color(FixtureColor { palettes, paint })
            .build(),
    );
    let mut layout = TextLayout::new();
    layout.set_text(
        "a",
        &TextStyle {
            families: vec![FontFamily::Named("Layered".into())],
            size_px: SIZE,
            ..TextStyle::default()
        },
    );
    let laid = layout.layout(&mut fonts);
    let key = place_glyph(&laid.lines[0].glyphs[0], 0.0, 0.0, true).key;
    (fonts, key)
}

fn drawn(fonts: &mut FontManager, key: &RasterKey, foreground: Srgba8) -> Bitmap {
    let image = Rasterizer::new().rasterize(fonts, &RasterKey { foreground, ..*key });
    let Some(GlyphImage::Color(bitmap)) = image else {
        panic!("the layered glyph draws in colour: {image:?}");
    };
    bitmap
}

fn middle(bitmap: &Bitmap) -> [u8; 4] {
    let at = (bitmap.height / 2 * bitmap.width + bitmap.width / 2) as usize * 4;
    bitmap.data[at..at + 4].try_into().expect("four channels")
}

#[test]
fn foreground_layers_take_the_text_colour() {
    let (mut fonts, key) = glyph(
        ColorPaint::Layers {
            entries: vec![0, FOREGROUND_ENTRY],
        },
        vec![palette(PaletteBackground::Unspecified, RED)],
    );
    for color in [WHITE, BLUE, BLACK] {
        assert_eq!(middle(&drawn(&mut fonts, &key, color)), color.0);
    }
}

#[test]
fn light_text_picks_the_palette_made_for_dark_backgrounds() {
    let (mut fonts, key) = glyph(
        ColorPaint::Layers { entries: vec![0] },
        vec![
            palette(PaletteBackground::Light, RED),
            palette(PaletteBackground::Dark, GREEN),
        ],
    );
    assert_eq!(middle(&drawn(&mut fonts, &key, BLACK)), RED);
    assert_eq!(middle(&drawn(&mut fonts, &key, WHITE)), GREEN);
}

#[test]
fn a_glyph_drawn_far_from_its_origin_is_not_cut_off() {
    let clip = ClipBox {
        x_min: 3000,
        y_min: 2000,
        x_max: 3600,
        y_max: 2800,
    };
    for clip in [Some(clip), None] {
        let (mut fonts, key) = glyph(
            ColorPaint::Shifted {
                entry: 0,
                dx: 3000,
                dy: 2000,
                clip,
            },
            vec![palette(PaletteBackground::Unspecified, RED)],
        );
        let bitmap = drawn(&mut fonts, &key, BLACK);
        assert_eq!(
            (bitmap.left, bitmap.top, bitmap.width, bitmap.height),
            (62, 54, 8, 14),
            "{clip:?}"
        );
    }
}

#[test]
fn only_glyphs_that_paint_with_the_text_colour_are_stored_once_per_colour() {
    let uploads = |entry: u16| {
        let (mut fonts, key) = glyph(
            ColorPaint::Layers {
                entries: vec![entry],
            },
            vec![palette(PaletteBackground::Unspecified, RED)],
        );
        let mut resolver = GlyphResolver::new();
        let mut residency = Residency::new(ResidencyConfig::default());
        residency.begin_frame();
        for foreground in [BLACK, WHITE, BLUE] {
            resolver
                .resolve(&mut residency, &mut fonts, &RasterKey { foreground, ..key })
                .expect("the glyph fits the atlas");
        }
        residency.finish_frame().uploads.len()
    };
    assert_eq!(uploads(0), 1);
    assert_eq!(uploads(FOREGROUND_ENTRY), 3);
}

#[test]
fn foreground_alpha_is_premultiplied_and_invisible_text_stays_blank() {
    let (mut fonts, key) = glyph(
        ColorPaint::Layers {
            entries: vec![FOREGROUND_ENTRY],
        },
        vec![palette(PaletteBackground::Unspecified, RED)],
    );
    assert_eq!(
        middle(&drawn(&mut fonts, &key, Srgba8::new(20, 60, 220, 128))),
        [10, 30, 110, 128]
    );
    assert!(drawn(&mut fonts, &key, Srgba8::new(20, 60, 220, 0)).is_empty());
}

#[test]
fn a_specific_palette_selects_an_untagged_colour_set_without_reusing_the_default_atlas_slot() {
    let (mut fonts, key) = glyph(
        ColorPaint::Layers { entries: vec![0] },
        vec![
            palette(PaletteBackground::Unspecified, RED),
            palette(PaletteBackground::Unspecified, GREEN),
        ],
    );
    let alternate = RasterKey {
        palette: Palette::Index(1),
        ..key
    };
    assert_eq!(middle(&drawn(&mut fonts, &key, BLACK)), RED);
    assert_eq!(middle(&drawn(&mut fonts, &alternate, BLACK)), GREEN);
    let mut resolver = GlyphResolver::new();
    let mut residency = Residency::new(ResidencyConfig::default());
    residency.begin_frame();
    for raster in [key, alternate, key] {
        resolver
            .resolve(&mut residency, &mut fonts, &raster)
            .unwrap();
    }
    assert_eq!(residency.finish_frame().uploads.len(), 2);
}
