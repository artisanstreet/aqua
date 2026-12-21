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

#[cfg(target_os = "linux")]
fn build_ebdt_font(bit_depth: u8, width: u8, height: u8) -> Vec<u8> {
    fn sfnt_checksum(data: &[u8]) -> u32 {
        let mut sum = 0u32;
        for chunk in data.chunks(4) {
            let mut word = [0u8; 4];
            word[..chunk.len()].copy_from_slice(chunk);
            sum = sum.wrapping_add(u32::from_be_bytes(word));
        }
        sum
    }

    // head (54 bytes)
    let mut head = vec![0u8; 54];
    head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[4..8].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    head[40..42].copy_from_slice(&1000i16.to_be_bytes());
    head[42..44].copy_from_slice(&1000i16.to_be_bytes());
    head[46..48].copy_from_slice(&8u16.to_be_bytes());
    head[48..50].copy_from_slice(&2i16.to_be_bytes());

    // hhea (36 bytes)
    let mut hhea = vec![0u8; 36];
    hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
    hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
    hhea[10..12].copy_from_slice(&600u16.to_be_bytes());
    hhea[34..36].copy_from_slice(&2u16.to_be_bytes());

    // maxp (32 bytes, v1.0, numGlyphs = 2)
    let mut maxp = vec![0u8; 32];
    maxp[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    maxp[4..6].copy_from_slice(&2u16.to_be_bytes());

    // hmtx (2 glyphs * 4 bytes)
    let mut hmtx = Vec::with_capacity(8);
    for _ in 0..2 {
        hmtx.extend_from_slice(&600u16.to_be_bytes());
        hmtx.extend_from_slice(&0i16.to_be_bytes());
    }

    // post (32 bytes, v3.0)
    let mut post = vec![0u8; 32];
    post[0..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());

    // loca (short format, 2 glyphs -> 3 u16 offsets) & empty glyf
    let loca = vec![0u8; 6];
    let glyf = vec![0u8; 4];

    // cmap: format 4 mapping 'A' (0x0041) -> glyph 1
    let mut cmap = Vec::new();
    cmap.extend_from_slice(&0u16.to_be_bytes()); // version
    cmap.extend_from_slice(&1u16.to_be_bytes()); // numTables
    cmap.extend_from_slice(&3u16.to_be_bytes()); // platformID: Windows
    cmap.extend_from_slice(&1u16.to_be_bytes()); // encodingID: Unicode BMP
    cmap.extend_from_slice(&12u32.to_be_bytes()); // offset

    // Format 4 subtable (2 segments: [0x0041..=0x0041], [0xFFFF..=0xFFFF])
    let subtable_len = 14 + 4 + 2 + 4 + 4 + 4;
    cmap.extend_from_slice(&4u16.to_be_bytes()); // format
    cmap.extend_from_slice(&(subtable_len as u16).to_be_bytes()); // length
    cmap.extend_from_slice(&0u16.to_be_bytes()); // language
    cmap.extend_from_slice(&4u16.to_be_bytes()); // segCountX2 (2 * 2)
    cmap.extend_from_slice(&4u16.to_be_bytes()); // searchRange
    cmap.extend_from_slice(&1u16.to_be_bytes()); // entrySelector
    cmap.extend_from_slice(&0u16.to_be_bytes()); // rangeShift
    cmap.extend_from_slice(&0x0041u16.to_be_bytes()); // endCode[0]
    cmap.extend_from_slice(&0xFFFFu16.to_be_bytes()); // endCode[1]
    cmap.extend_from_slice(&0u16.to_be_bytes()); // reservedPad
    cmap.extend_from_slice(&0x0041u16.to_be_bytes()); // startCode[0]
    cmap.extend_from_slice(&0xFFFFu16.to_be_bytes()); // startCode[1]
    cmap.extend_from_slice(&((-0x0040i16) as u16).to_be_bytes()); // idDelta[0]: 0x41 - 0x40 = 1
    cmap.extend_from_slice(&1u16.to_be_bytes()); // idDelta[1]
    cmap.extend_from_slice(&0u16.to_be_bytes()); // idRangeOffset[0]
    cmap.extend_from_slice(&0u16.to_be_bytes()); // idRangeOffset[1]

    // name: family "EbdtTest", subfamily "Regular"
    let family: Vec<u8> = "EbdtTest"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let style: Vec<u8> = "Regular"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let mut name = Vec::new();
    name.extend_from_slice(&0u16.to_be_bytes()); // format
    name.extend_from_slice(&2u16.to_be_bytes()); // count
    name.extend_from_slice(&(6u16 + 2 * 12).to_be_bytes()); // stringOffset

    // Record 1: family
    name.extend_from_slice(&3u16.to_be_bytes());
    name.extend_from_slice(&1u16.to_be_bytes());
    name.extend_from_slice(&0x0409u16.to_be_bytes());
    name.extend_from_slice(&1u16.to_be_bytes());
    name.extend_from_slice(&(family.len() as u16).to_be_bytes());
    name.extend_from_slice(&0u16.to_be_bytes());
    // Record 2: subfamily
    name.extend_from_slice(&3u16.to_be_bytes());
    name.extend_from_slice(&1u16.to_be_bytes());
    name.extend_from_slice(&0x0409u16.to_be_bytes());
    name.extend_from_slice(&2u16.to_be_bytes());
    name.extend_from_slice(&(style.len() as u16).to_be_bytes());
    name.extend_from_slice(&(family.len() as u16).to_be_bytes());
    name.extend_from_slice(&family);
    name.extend_from_slice(&style);

    // EBDT: v2.0 + format 1 glyph (SmallGlyphMetrics + byte-aligned bitmap data)
    let row_bytes = (usize::from(width) * usize::from(bit_depth)).div_ceil(8);
    let glyph_data_len = 5 + row_bytes * usize::from(height);
    let mut ebdt = Vec::with_capacity(4 + glyph_data_len);
    ebdt.extend_from_slice(&0x0002_0000u32.to_be_bytes()); // version 2.0
    ebdt.push(height);
    ebdt.push(width);
    ebdt.push(0); // bearingX
    ebdt.push(height); // bearingY
    ebdt.push(width); // advance
    ebdt.resize(4 + glyph_data_len, 0xFF);

    // EBLC: v2.0, 1 BitmapSizeTable (ppemX=16, ppemY=16, bitDepth), IndexSubTable1
    let mut eblc = Vec::new();
    eblc.extend_from_slice(&0x0002_0000u32.to_be_bytes()); // version 2.0
    eblc.extend_from_slice(&1u32.to_be_bytes()); // numSizes

    // BitmapSize (48 bytes)
    eblc.extend_from_slice(&56u32.to_be_bytes()); // indexSubTableArrayOffset (8 + 48)
    eblc.extend_from_slice(&24u32.to_be_bytes()); // indexTablesSize (8 + 16)
    eblc.extend_from_slice(&1u32.to_be_bytes()); // numberOfIndexSubTables
    eblc.extend_from_slice(&0u32.to_be_bytes()); // colorRef

    // hori SbitLineMetrics (12 bytes)
    eblc.extend_from_slice(&[16, 0, width, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    // vert SbitLineMetrics (12 bytes)
    eblc.extend_from_slice(&[0u8; 12]);
    eblc.extend_from_slice(&1u16.to_be_bytes()); // startGlyphIndex
    eblc.extend_from_slice(&1u16.to_be_bytes()); // endGlyphIndex
    eblc.push(16); // ppemX
    eblc.push(16); // ppemY
    eblc.push(bit_depth); // bitDepth
    eblc.push(1); // flags (horizontal)

    // IndexSubTableArray (8 bytes)
    eblc.extend_from_slice(&1u16.to_be_bytes()); // firstGlyphIndex
    eblc.extend_from_slice(&1u16.to_be_bytes()); // lastGlyphIndex
    eblc.extend_from_slice(&8u32.to_be_bytes()); // additionalOffsetToIndexSubtable

    // IndexSubTable1 (16 bytes)
    eblc.extend_from_slice(&1u16.to_be_bytes()); // indexFormat = 1
    eblc.extend_from_slice(&1u16.to_be_bytes()); // imageFormat = 1
    eblc.extend_from_slice(&4u32.to_be_bytes()); // imageDataOffset
    eblc.extend_from_slice(&0u32.to_be_bytes()); // sbitOffsets[0]
    eblc.extend_from_slice(&(glyph_data_len as u32).to_be_bytes()); // sbitOffsets[1]

    let mut tables: Vec<([u8; 4], Vec<u8>)> = vec![
        (*b"EBDT", ebdt),
        (*b"EBLC", eblc),
        (*b"cmap", cmap),
        (*b"glyf", glyf),
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"maxp", maxp),
        (*b"name", name),
        (*b"post", post),
    ];
    tables.sort_by_key(|(tag, _)| *tag);

    let num_tables = tables.len() as u16;
    let entry_selector = (u16::BITS - 1 - num_tables.leading_zeros()) as u16;
    let search_range = (1u16 << entry_selector) * 16;
    let range_shift = num_tables * 16 - search_range;

    let mut font = Vec::new();
    font.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    font.extend_from_slice(&num_tables.to_be_bytes());
    font.extend_from_slice(&search_range.to_be_bytes());
    font.extend_from_slice(&entry_selector.to_be_bytes());
    font.extend_from_slice(&range_shift.to_be_bytes());

    let mut offset = 12 + tables.len() * 16;
    let mut head_offset = 0usize;
    for (tag, data) in &tables {
        if tag == b"head" {
            head_offset = offset;
        }
        font.extend_from_slice(tag);
        font.extend_from_slice(&sfnt_checksum(data).to_be_bytes());
        font.extend_from_slice(&(offset as u32).to_be_bytes());
        font.extend_from_slice(&(data.len() as u32).to_be_bytes());
        offset += (data.len() + 3) & !3;
    }
    for (_, data) in &tables {
        font.extend_from_slice(data);
        while !font.len().is_multiple_of(4) {
            font.push(0);
        }
    }
    let check_adj = 0xB1B0_AFBAu32.wrapping_sub(sfnt_checksum(&font));
    font[head_offset + 8..head_offset + 12].copy_from_slice(&check_adj.to_be_bytes());
    font
}

#[cfg(target_os = "linux")]
#[test]
fn embedded_gray2_and_gray4_bitmaps_do_not_read_past_pitch() {
    for bit_depth in [2u8, 4u8] {
        let mut db = FontDatabase::empty();
        db.load_bytes(build_ebdt_font(bit_depth, 64, 4));
        let id = db
            .faces()
            .next()
            .expect("synthetic EBLC/EBDT font loads")
            .id;
        let face = db.face_bytes(id).expect("face bytes");
        let mut rasterizer = NativeRasterizer::new();
        let req = NativeRasterRequest {
            face: &face,
            glyph_id: 1,
            size_px: 16.0,
            subpixel_x: 0.0,
            prefer_subpixel: false,
            ink: Ink::Any,
            variations: &[],
        };
        assert!(
            rasterizer.rasterize(&req).is_none(),
            "unsupported bitDepth={bit_depth} embedded bitmap should return None"
        );
    }

    // Sanity check: the same synthetic EBLC/EBDT structure with bitDepth=8
    // produces FT_PIXEL_MODE_GRAY and rasterizes cleanly.
    let mut db = FontDatabase::empty();
    db.load_bytes(build_ebdt_font(8, 64, 4));
    let id = db
        .faces()
        .next()
        .expect("synthetic 8-bit EBLC/EBDT font loads")
        .id;
    let face = db.face_bytes(id).expect("face bytes");
    let mut rasterizer = NativeRasterizer::new();
    let req = NativeRasterRequest {
        face: &face,
        glyph_id: 1,
        size_px: 16.0,
        subpixel_x: 0.0,
        prefer_subpixel: false,
        ink: Ink::Any,
        variations: &[],
    };
    let Some(NativeGlyph::Gray(bmp)) = rasterizer.rasterize(&req) else {
        panic!("8-bit EBLC/EBDT strike should rasterize as NativeGlyph::Gray");
    };
    assert_eq!(bmp.width, 64);
    assert_eq!(bmp.height, 4);
    assert_eq!(bmp.data.len(), 64 * 4);
    assert!(bmp.data.iter().all(|&b| b == 0xFF));
}

#[cfg(target_os = "linux")]
#[test]
fn failed_glyph_loads_report_the_face_and_glyph_without_poisoning_the_face() {
    use aqua_fonts_system::raster::NativeRasterError;

    let mut rasterizer = NativeRasterizer::new();
    let face = face();
    let font = FontRef::new(face.bytes()).unwrap();
    let request = NativeRasterRequest {
        face: &face,
        glyph_id: u16::MAX,
        size_px: SIZE,
        subpixel_x: 0.0,
        prefer_subpixel: false,
        ink: Ink::Any,
        variations: &[],
    };
    assert!(rasterizer.rasterize(&request).is_none());
    assert!(matches!(
        rasterizer.take_error(),
        Some(NativeRasterError::LoadGlyph { index, glyph: u16::MAX, code })
            if index == face.index() && code != 0
    ));
    let valid = |ch: char| NativeRasterRequest {
        glyph_id: font.charmap().map(ch).unwrap().to_u32().try_into().unwrap(),
        ..request
    };
    assert!(matches!(
        rasterizer.rasterize(&valid('H')),
        Some(NativeGlyph::Gray(bitmap)) if bitmap.data.iter().any(|coverage| *coverage > 0)
    ));
    assert!(rasterizer.rasterize(&valid(' ')).is_none());
    assert!(rasterizer.take_error().is_none());
}
