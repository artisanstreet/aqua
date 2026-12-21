use aqua_core::Srgba8;
use aqua_fonts_system::testing::{
    ColorPaint, FixtureColor, FixtureFont, FixturePalette, PaletteBackground,
};
use aqua_text::raster::{
    place_glyph, Bitmap, GlyphImage, Palette, RasterKey, Rasterizer, SvgGlyphError,
};
use aqua_text::{FontFamily, FontManager, TextLayout, TextStyle};
use flate2::write::GzEncoder;
use flate2::Compression;
use std::io::Write;

const SHARED: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
    <defs><path id="square" d="M0 -60 H40 V-20 H0 Z"/></defs>
    <g id="glyph1" transform="translate(-20 0)"><use href="#square" fill="currentColor"/></g>
    <g id="glyph2" transform="translate(10 0)"><use href="#square" fill="var(--color0, rgb(5,200,90))"/></g>
</svg>"##;

fn layout(document: Vec<u8>, palettes: Vec<FixturePalette>) -> (FontManager, Vec<RasterKey>) {
    let mut fonts = FontManager::new_without_system_fonts();
    fonts.load_font_bytes(
        FixtureFont::new("Pictographs")
            .covering(['a', 'b'])
            .color(FixtureColor {
                palettes,
                paint: ColorPaint::Svg(document),
            })
            .build(),
    );
    let mut layout = TextLayout::new();
    layout.set_text(
        "ab",
        &TextStyle {
            families: vec![FontFamily::Named("Pictographs".into())],
            size_px: 20.0,
            ..TextStyle::default()
        },
    );
    let laid = layout.layout(&mut fonts);
    let keys = laid.lines[0]
        .glyphs
        .iter()
        .map(|glyph| {
            let key = place_glyph(glyph, 0.0, 0.0, true).key;
            RasterKey {
                subpixel: 0,
                foreground: Srgba8::new(240, 80, 160, 255),
                ..key
            }
        })
        .collect();
    (fonts, keys)
}

fn color(fonts: &mut FontManager, key: &RasterKey) -> Bitmap {
    let mut rasterizer = Rasterizer::native();
    let image = rasterizer.rasterize(fonts, key);
    let Some(GlyphImage::Color(bitmap)) = image else {
        panic!(
            "SVG glyph should render in colour: {:?}",
            rasterizer.take_svg_error()
        );
    };
    bitmap
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut writer = GzEncoder::new(Vec::new(), Compression::fast());
    writer.write_all(bytes).unwrap();
    writer.finish().unwrap()
}

#[test]
fn each_glyph_draws_only_its_own_shape_with_the_correct_baseline_and_ink() {
    for document in [SHARED.to_vec(), gzip(SHARED)] {
        let (mut fonts, keys) = layout(document, Vec::new());
        let first = color(&mut fonts, &keys[0]);
        assert_eq!(
            (first.left, first.top, first.width, first.height),
            (-4, 12, 8, 8)
        );
        assert_eq!(first.data, [240, 80, 160, 255].repeat(64));
        let second = color(&mut fonts, &keys[1]);
        assert_eq!(
            (second.left, second.top, second.width, second.height),
            (2, 12, 8, 8)
        );
        assert_eq!(second.data, [5, 200, 90, 255].repeat(64));
    }
}

#[test]
fn palette_entries_and_alpha_override_svg_fallback_colours() {
    let palettes = [[50, 100, 150, 255], [128, 64, 32, 128]].map(|color| FixturePalette {
        background: PaletteBackground::Unspecified,
        colors: vec![color],
    });
    let (mut fonts, keys) = layout(SHARED.to_vec(), Vec::from(palettes));
    assert_eq!(
        color(&mut fonts, &keys[1]).data,
        [50, 100, 150, 255].repeat(64)
    );
    let alternate = RasterKey {
        palette: Palette::Index(1),
        ..keys[1]
    };
    assert_eq!(
        color(&mut fonts, &alternate).data,
        [64, 32, 16, 128].repeat(64)
    );
}

#[test]
fn a_malformed_or_oversized_glyph_uses_the_outline_instead() {
    for document in [
        gzip(&vec![b' '; 4*1024*1024+1]),
        vec![0x1f,0x8b,0],
        br#"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph1"><image href="file:///invalid"/></g></svg>"#.to_vec(),
        br#"<svg xmlns="http://www.w3.org/2000/svg"><rect id="glyph1" width="10000000" height="900"/></svg>"#.to_vec()
    ] {
        let (mut fonts,keys) = layout(document,Vec::new());
        let mut rasterizer = Rasterizer::new();
        assert!(matches!(rasterizer.rasterize(&mut fonts,&keys[0]),Some(GlyphImage::Mask(_))));
        assert!(matches!(rasterizer.take_svg_error(),Some(SvgGlyphError::TooLarge{..}|SvgGlyphError::Inflate{..}|SvgGlyphError::Unsupported{..}|SvgGlyphError::Bounds{..})));
    }
}

#[test]
fn gradients_and_text_colour_share_a_compressed_glyph() {
    let icons = br##"<svg xmlns="http://www.w3.org/2000/svg">
        <defs>
            <linearGradient id="sky" x1="0" y1="0" x2="0" y2="1">
                <stop stop-color="#43ccff"/><stop offset="1" stop-color="#4840dc"/>
            </linearGradient>
        </defs>
        <g id="glyph1">
            <circle cx="300" cy="-360" r="260" fill="url(#sky)"/>
            <path d="M170 -360 L264 -266 L430 -452" fill="none" stroke="white" stroke-width="58" stroke-linecap="round" stroke-linejoin="round"/>
        </g>
        <g id="glyph2">
            <path d="M300 -650 L385 -473 L575 -450 L430 -307 L470 -120 L300 -208 L130 -120 L170 -307 L25 -450 L215 -473 Z" fill="#ffbb30" stroke="currentColor" stroke-width="26" stroke-linejoin="round"/>
        </g>
    </svg>"##;
    let (mut fonts, keys) = layout(gzip(icons), Vec::new());
    let large = |key: RasterKey| RasterKey {
        size_bits: 100.0f32.to_bits(),
        ..key
    };
    let circle = color(&mut fonts, &large(keys[0]));
    let blue = |y: u32| circle.data[((y * circle.width + circle.width / 2) * 4 + 1) as usize];
    assert!(blue(5) > blue(circle.height - 5) + 80);
    let star = color(&mut fonts, &large(keys[1]));
    let pixels = star.data.as_chunks::<4>().0;
    assert!(pixels.contains(&keys[1].foreground.0));
    assert!(pixels.contains(&[255, 187, 48, 255]));
}
