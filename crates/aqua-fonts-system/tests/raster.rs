use aqua_fonts_system::raster::{
    Ink, NativeGlyph, NativeRasterRequest, NativeRasterizer, Variation,
};
use aqua_fonts_system::{FaceBytes, FontDatabase};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider, Tag};

const FONT: &[u8] = include_bytes!("fonts/spline-sans-variable.ttf");
const SIZE: f32 = 48.0;
const TEXT: &str = "Hgo";
const LIGHT: f32 = 300.0;
const BOLD: f32 = 700.0;
const TOLERANCE: f64 = 0.08;
const CURVE_STEPS: u32 = 24;

#[derive(Default)]
struct Area {
    twice_signed: f64,
    start: (f64, f64),
    last: (f64, f64),
}

impl Area {
    fn edge(&mut self, to: (f64, f64)) {
        self.twice_signed += self.last.0 * to.1 - to.0 * self.last.1;
        self.last = to;
    }

    fn total(&self) -> f64 {
        self.twice_signed.abs() / 2.0
    }
}

impl OutlinePen for Area {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = (f64::from(x), f64::from(y));
        self.last = self.start;
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.edge((f64::from(x), f64::from(y)));
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let from = self.last;
        let control = (f64::from(cx), f64::from(cy));
        let to = (f64::from(x), f64::from(y));
        for step in 1..=CURVE_STEPS {
            let t = f64::from(step) / f64::from(CURVE_STEPS);
            let u = 1.0 - t;
            self.edge((
                u * u * from.0 + 2.0 * u * t * control.0 + t * t * to.0,
                u * u * from.1 + 2.0 * u * t * control.1 + t * t * to.1,
            ));
        }
    }

    fn curve_to(&mut self, c0x: f32, c0y: f32, c1x: f32, c1y: f32, x: f32, y: f32) {
        let from = self.last;
        let first = (f64::from(c0x), f64::from(c0y));
        let second = (f64::from(c1x), f64::from(c1y));
        let to = (f64::from(x), f64::from(y));
        for step in 1..=CURVE_STEPS {
            let t = f64::from(step) / f64::from(CURVE_STEPS);
            let u = 1.0 - t;
            let point = |a: f64, b: f64, c: f64, d: f64| {
                u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
            };
            self.edge((
                point(from.0, first.0, second.0, to.0),
                point(from.1, first.1, second.1, to.1),
            ));
        }
    }

    fn close(&mut self) {
        let start = self.start;
        self.edge(start);
    }
}

fn face() -> FaceBytes {
    let mut database = FontDatabase::empty();
    database.load_static(FONT);
    let id = database.faces().next().expect("the fixture has a face").id;
    database.face_bytes(id).expect("fixture bytes")
}

fn outline_area(font: &FontRef<'_>, glyph: GlyphId, weight: f32) -> f64 {
    let location = font.axes().location([(Tag::new(b"wght"), weight)]);
    let outline = font
        .outline_glyphs()
        .get(glyph)
        .expect("the fixture has outlines");
    let mut area = Area::default();
    outline
        .draw(
            DrawSettings::unhinted(Size::new(SIZE), LocationRef::from(&location)),
            &mut area,
        )
        .expect("the outline draws");
    area.total()
}

fn native_ink(
    rasterizer: &mut NativeRasterizer,
    face: &FaceBytes,
    glyph_id: u16,
    weight: f32,
) -> f64 {
    let variations = [Variation {
        tag: *b"wght",
        value: weight,
    }];
    let request = NativeRasterRequest {
        face,
        glyph_id,
        size_px: SIZE,
        subpixel_x: 0.0,
        prefer_subpixel: false,
        ink: Ink::Any,
        variations: &variations,
    };
    let bitmap = match rasterizer.rasterize(&request) {
        Some(NativeGlyph::Gray(bitmap)) => bitmap,
        Some(NativeGlyph::SubpixelRgb(_)) => {
            panic!("glyph {glyph_id} was drawn with subpixel coverage when greyscale was asked for")
        }
        None => panic!("the native rasterizer refused glyph {glyph_id} at weight {weight}"),
    };
    bitmap
        .data
        .iter()
        .map(|&coverage| f64::from(coverage) / 255.0)
        .sum()
}

#[test]
fn variable_fonts_are_drawn_natively_at_the_requested_weight() {
    let face = face();
    let font = FontRef::from_index(face.bytes(), face.index()).expect("the fixture parses");
    let mut rasterizer = NativeRasterizer::new();
    let mut failures = Vec::new();
    for character in TEXT.chars() {
        let glyph = font
            .charmap()
            .map(character)
            .expect("the fixture maps the text");
        let glyph_id = u16::try_from(glyph.to_u32()).expect("fixture glyph ids fit u16");
        let outline_gain = outline_area(&font, glyph, BOLD) - outline_area(&font, glyph, LIGHT);
        let drawn_gain = native_ink(&mut rasterizer, &face, glyph_id, BOLD)
            - native_ink(&mut rasterizer, &face, glyph_id, LIGHT);
        let error = (drawn_gain - outline_gain).abs() / outline_gain;
        if error > TOLERANCE {
            failures.push(format!(
                "'{character}' from weight {LIGHT} to {BOLD}: drew {drawn_gain:.0} px more ink, the outline grows by {outline_gain:.0} px ({:.0}% off)",
                error * 100.0
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "native text ignores the font weight:\n{}",
        failures.join("\n")
    );
}

#[cfg(target_os = "linux")]
fn drawn_on(desktop: aqua_fonts_system::raster::DesktopText, prefer_subpixel: bool) -> NativeGlyph {
    let face = face();
    let font = FontRef::from_index(face.bytes(), face.index()).expect("the fixture parses");
    let glyph = font.charmap().map('g').expect("the fixture maps 'g'");
    let mut rasterizer = NativeRasterizer::new();
    rasterizer.follow_desktop(desktop);
    let request = NativeRasterRequest {
        face: &face,
        glyph_id: u16::try_from(glyph.to_u32()).expect("fixture glyph ids fit u16"),
        size_px: SIZE,
        subpixel_x: 0.0,
        prefer_subpixel,
        ink: Ink::Any,
        variations: &[],
    };
    rasterizer
        .rasterize(&request)
        .expect("FreeType draws 'g' from the fixture")
}

#[cfg(target_os = "linux")]
fn smoothing(
    smoothing: aqua_fonts_system::raster::Smoothing,
) -> aqua_fonts_system::raster::DesktopText {
    aqua_fonts_system::raster::DesktopText {
        smoothing: Some(smoothing),
        hinting: Some(aqua_fonts_system::raster::Hinting::Slight),
    }
}

#[cfg(target_os = "linux")]
#[test]
fn desktops_without_antialiasing_get_hard_edged_text() {
    use aqua_fonts_system::raster::Smoothing;
    let NativeGlyph::Gray(aliased) = drawn_on(smoothing(Smoothing::Aliased), true) else {
        panic!("aliased text is a coverage mask");
    };
    assert!(
        aliased
            .data
            .iter()
            .all(|&coverage| coverage == 0 || coverage == 255),
        "aliased text has partially covered pixels"
    );
    let NativeGlyph::Gray(smooth) = drawn_on(smoothing(Smoothing::Grayscale), true) else {
        panic!("greyscale text is a coverage mask");
    };
    assert!(
        smooth
            .data
            .iter()
            .any(|&coverage| coverage > 0 && coverage < 255),
        "greyscale text has no smoothed edges"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn bgr_screens_get_their_subpixels_in_bgr_order() {
    use aqua_fonts_system::raster::{Smoothing, SubpixelLayout};
    let NativeGlyph::SubpixelRgb(rgb) =
        drawn_on(smoothing(Smoothing::Subpixel(SubpixelLayout::Rgb)), true)
    else {
        panic!("RGB subpixel text has per-channel coverage");
    };
    let NativeGlyph::SubpixelRgb(bgr) =
        drawn_on(smoothing(Smoothing::Subpixel(SubpixelLayout::Bgr)), true)
    else {
        panic!("BGR subpixel text has per-channel coverage");
    };
    assert!(
        rgb.data
            .as_chunks::<3>()
            .0
            .iter()
            .any(|[red, _, blue]| red != blue),
        "subpixel text has no colour fringes"
    );
    let swapped: Vec<[u8; 3]> = rgb
        .data
        .as_chunks::<3>()
        .0
        .iter()
        .map(|[red, green, blue]| [*blue, *green, *red])
        .collect();
    assert_eq!(bgr.data.as_chunks::<3>().0, swapped.as_slice());
}

#[cfg(target_os = "linux")]
#[test]
fn vertical_subpixel_screens_get_greyscale_text_instead_of_horizontal_fringes() {
    use aqua_fonts_system::raster::{Smoothing, SubpixelLayout};
    assert!(matches!(
        drawn_on(
            smoothing(Smoothing::Subpixel(SubpixelLayout::VerticalRgb)),
            true
        ),
        NativeGlyph::Gray(_)
    ));
}
