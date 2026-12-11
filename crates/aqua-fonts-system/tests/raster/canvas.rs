use aqua_fonts_system::raster::canvas::{
    ink_band, ink_grey, paper_for, recover, CanvasCharacters, CanvasFrame,
};
use aqua_fonts_system::raster::{Ink, NativeBitmap, NativeGlyph};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, GlyphId, MetadataProvider};

const FONT: &[u8] = include_bytes!("../fonts/spline-sans-variable.ttf");

const FRAME: CanvasFrame = CanvasFrame {
    left: -1,
    top: 9,
    width: 2,
    height: 1,
};

#[test]
fn glyphs_are_drawn_from_the_character_that_maps_to_them_and_shaped_glyphs_are_left_to_aqua() {
    let font = FontRef::new(FONT).expect("the fixture parses");
    let charmap = font.charmap();
    let characters = CanvasCharacters::of(&font);
    for character in "Artisan Street, 2026! éßü"
        .chars()
        .filter(|c| !c.is_whitespace())
    {
        let glyph = charmap.map(character).expect("the fixture maps the sample");
        let glyph_id = u16::try_from(glyph.to_u32()).expect("fixture glyph ids fit u16");
        let drawn = characters
            .character(glyph_id)
            .unwrap_or_else(|| panic!("'{character}' has no canvas character"));
        assert_eq!(
            charmap.map(drawn),
            Some(glyph),
            "'{character}' would be drawn as '{drawn}', a different glyph"
        );
    }
    let mapped: std::collections::HashSet<GlyphId> =
        charmap.mappings().map(|(_, glyph)| glyph).collect();
    let glyph_count = font.maxp().expect("maxp").num_glyphs();
    let shaped: Vec<u16> = (1..glyph_count)
        .filter(|glyph| !mapped.contains(&GlyphId::new(u32::from(*glyph))))
        .collect();
    assert!(
        !shaped.is_empty(),
        "the fixture has glyphs only reachable by shaping"
    );
    for glyph in shaped {
        assert_eq!(
            characters.character(glyph),
            None,
            "glyph {glyph} needs shaping"
        );
    }
    assert_eq!(characters.character(0), None);
    for mark in ['\u{0301}', '\u{00AD}'] {
        let glyph = charmap.map(mark).expect("the fixture maps the mark");
        let glyph_id = u16::try_from(glyph.to_u32()).expect("fixture glyph ids fit u16");
        assert_eq!(
            characters.character(glyph_id),
            None,
            "{mark:?} is not drawn alone"
        );
    }
}

#[test]
fn text_greys_share_the_browsers_luminance_bands_of_32_levels() {
    let band = |level: u8| ink_band(f32::from(level) / 255.0);
    assert_eq!(band(0), band(31));
    assert_ne!(band(31), band(32));
    assert_eq!(band(224), band(255));
    assert_eq!(band(255), Ink::Band(7));
    for level in [0u8, 31, 32, 100, 127, 128, 200, 255] {
        let grey = ink_grey(band(level));
        assert_eq!(
            band(grey),
            band(level),
            "grey {grey} leaves the band of {level}"
        );
    }
    assert_eq!(ink_grey(Ink::Any), 255);
}

#[test]
fn canvas_pixels_turn_back_into_the_coverage_drawn_in_the_ink() {
    let white = ink_grey(Ink::Band(7));
    assert_eq!(paper_for(white), 0);
    assert_eq!(
        recover(&[255, 128, 0, 255, 0, 0, 0, 255], white, FRAME),
        NativeGlyph::SubpixelRgb(NativeBitmap {
            left: -1,
            top: 9,
            width: 2,
            height: 1,
            data: vec![255, 128, 0, 0, 0, 0],
        })
    );
    let dark = ink_grey(Ink::Band(1));
    assert_eq!(paper_for(dark), 255);
    assert_eq!(
        recover(&[dark, dark, dark, 255, 255, 255, 255, 255], dark, FRAME),
        NativeGlyph::Gray(NativeBitmap {
            left: -1,
            top: 9,
            width: 2,
            height: 1,
            data: vec![255, 0],
        })
    );
}
