use aqua_fonts_system::raster::canvas::{
    ink_band, ink_grey, paper_for, presents_as_emoji, recover, standalone, transparent,
    BrowserGlyph, CanvasFrame, CanvasTexts, Graphemes,
};
use aqua_fonts_system::raster::{Ink, NativeBitmap, NativeGlyph};
use aqua_fonts_system::{raster::canvas::BrowserFamilies, Generic};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider};

const FONT: &[u8] = include_bytes!("../fonts/spline-sans-variable.ttf");

const FRAME: CanvasFrame = CanvasFrame {
    left: -1,
    top: 9,
    width: 2,
    height: 1,
};

fn glyph_of(font: &FontRef<'_>, character: char) -> u16 {
    let glyph = font
        .charmap()
        .map(character)
        .expect("the fixture maps the sample");
    u16::try_from(glyph.to_u32()).expect("fixture glyph ids fit u16")
}

fn shape(text: &str) -> Vec<u16> {
    let font = harfrust::FontRef::new(FONT).expect("the fixture shapes");
    let data = harfrust::ShaperData::new(&font);
    let mut buffer = harfrust::UnicodeBuffer::new();
    buffer.push_str(text);
    buffer.guess_segment_properties();
    data.shaper(&font)
        .build()
        .shape(buffer, harfrust::ShapeOptions::new())
        .glyph_infos()
        .iter()
        .map(|info| info.glyph_id as u16)
        .collect()
}

#[test]
fn every_glyph_is_drawn_from_text_that_shapes_to_exactly_that_glyph() {
    let font = FontRef::new(FONT).expect("the fixture parses");
    let texts = CanvasTexts::of(&font).expect("the fixture parses");
    let harf = harfrust::FontRef::new(FONT).unwrap();
    let data = harfrust::ShaperData::new(&harf);
    let shaper = data.shaper(&harf).build();
    for character in "Artisan Street, 2026! éßü"
        .chars()
        .filter(|c| !c.is_whitespace())
    {
        assert!(
            texts.text(&shaper, glyph_of(&font, character)).is_some(),
            "'{character}' has no canvas text"
        );
    }
    let mut ligatures = 0;
    for glyph in 1..font.maxp().expect("maxp").num_glyphs() {
        if let Some(text) = texts.text(&shaper, glyph) {
            assert_eq!(shape(&text), [glyph], "{text:?} draws another glyph");
            ligatures += usize::from(text.chars().count() > 1);
        }
    }
    assert!(ligatures > 0, "the fixture's ligatures are drawable");
    for ligature in ["fi", "fl"] {
        let ligature_glyphs = shape(ligature);
        assert_eq!(ligature_glyphs.len(), 1);
        assert_eq!(
            texts.text(&shaper, ligature_glyphs[0]).as_deref(),
            Some(ligature)
        );
    }
    assert_eq!(texts.text(&shaper, 0), None);
    for mark in ['\u{0301}', '\u{00AD}'] {
        assert_eq!(
            texts.text(&shaper, glyph_of(&font, mark)),
            None,
            "{mark:?} is not drawn alone"
        );
    }
}

fn collection_of(fonts: &[&[u8]]) -> Vec<u8> {
    let header = 12 + fonts.len() * 4;
    let mut file = Vec::new();
    file.extend(b"ttcf");
    file.extend([0, 1, 0, 0]);
    file.extend((fonts.len() as u32).to_be_bytes());
    let mut start = header;
    for font in fonts {
        file.extend((start as u32).to_be_bytes());
        start += font.len().next_multiple_of(4);
    }
    for font in fonts {
        let base = file.len() as u32;
        let tables = usize::from(u16::from_be_bytes([font[4], font[5]]));
        let mut moved = font.to_vec();
        for record in 0..tables {
            let at = 12 + record * 16 + 8;
            let offset = u32::from_be_bytes(moved[at..at + 4].try_into().unwrap());
            moved[at..at + 4].copy_from_slice(&(offset + base).to_be_bytes());
        }
        moved.resize(moved.len().next_multiple_of(4), 0);
        file.extend(moved);
    }
    file
}

#[test]
fn a_face_taken_out_of_a_collection_stands_on_its_own() {
    let collection = collection_of(&[FONT, FONT]);
    let face = standalone(&collection, 1).expect("the collection has a second face");
    let (original, extracted) = (
        FontRef::new(FONT).unwrap(),
        FontRef::new(&face).expect("the extracted face parses"),
    );
    let tables = |font: &FontRef<'_>| -> Vec<_> {
        font.table_directory
            .table_records()
            .iter()
            .map(|record| {
                let mut data = font.table_data(record.tag()).unwrap().as_bytes().to_vec();
                if record.tag() == skrifa::Tag::new(b"head") {
                    data[8..12].fill(0);
                }
                (record.tag(), data)
            })
            .collect()
    };
    assert!(tables(&original) == tables(&extracted));
    assert_eq!(
        face.as_chunks::<4>().0.iter().fold(0_u32, |sum, word| sum
            .wrapping_add(u32::from_be_bytes(*word))),
        0xB1B0_AFBA
    );
    assert!(standalone(&collection, 2).is_err());
    assert_eq!(standalone(FONT, 0).as_deref(), Ok(FONT));
    assert!(standalone(FONT, 1).is_err());
    assert!(standalone(&collection[..collection.len() / 2], 1).is_err());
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

#[test]
fn browser_fallback_preserves_full_graphemes_across_unicode_planes() {
    let mut glyphs = Graphemes::default();
    let samples = [
        "a",
        "界",
        "\u{ffff}",
        "\u{10000}",
        "👨‍👩‍👧‍👦",
        "👍🏿",
        "e\u{301}",
        "\u{10ffff}",
    ];
    let codes = samples.map(|text| glyphs.glyph(text));
    for (text, (page, glyph)) in samples.iter().zip(codes) {
        assert_ne!(glyph, 0);
        assert_eq!(glyphs.glyph(text), (page, glyph));
        assert_eq!(glyphs.text(page, glyph).as_deref(), Some(*text));
    }
    assert!(presents_as_emoji("👋🏽"));
    assert!(presents_as_emoji("❤️"));
    assert!(!presents_as_emoji("☕︎"));
}

#[test]
fn fallback_preserves_color_emoji_and_tints_plain_text() {
    let BrowserGlyph::Mask(mask) = transparent(vec![255, 255, 255, 180, 0, 0, 0, 0], FRAME) else {
        panic!("plain text must take its color from the style");
    };
    assert_eq!(mask.data, [180, 0]);
    let BrowserGlyph::Color(color) = transparent(vec![255, 128, 4, 128, 50, 80, 90, 255], FRAME)
    else {
        panic!("a color glyph must keep its own colors");
    };
    assert_eq!(color.data, [128, 64, 2, 128, 50, 80, 90, 255]);
}

#[test]
fn browser_font_access_keeps_applicable_families_in_order_and_always_ends_with_a_generic() {
    let fonts = BrowserFamilies::available(&[
        "WenQuanYiZenHei".into(),
        "DejaVuSans".into(),
        "NotoColorEmoji".into(),
        "Injected\", serif".into(),
        "DejaVuSans".into(),
    ]);
    assert_eq!(
        fonts.css(Generic::SansSerif),
        "\"DejaVu Sans\", \"WenQuanYi Zen Hei\", sans-serif"
    );
    assert_eq!(
        fonts.css(Generic::Emoji),
        "\"Noto Color Emoji\", emoji, sans-serif"
    );
    assert_eq!(fonts.css(Generic::Monospace), "monospace");
    assert_eq!(
        BrowserFamilies::available(&[]).css(Generic::SansSerif),
        "sans-serif"
    );
}
