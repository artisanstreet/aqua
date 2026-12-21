use aqua_fonts_system::testing::FixtureFont;
use aqua_text::{FontFamily, FontManager, TextLayout, TextStyle};

fn styled(families: &[&str]) -> TextStyle {
    TextStyle {
        families: families
            .iter()
            .map(|name| FontFamily::Named((*name).into()))
            .collect(),
        ..TextStyle::default()
    }
}

fn family_for(fonts: &mut FontManager, style: &TextStyle, text: &str) -> String {
    let mut layout = TextLayout::new();
    layout.set_text(text, style);
    let face = layout.layout(fonts).lines[0].glyphs[0].font_id;
    fonts.postscript_name(face).unwrap().to_owned()
}

#[test]
fn han_fallback_follows_the_locale_and_keeps_explicit_families_first() {
    let mut fonts = FontManager::new_without_system_fonts();
    fonts.load_font_bytes(FixtureFont::new("Article").ascii().build());
    for tag in ["SC", "TC", "HK", "JP", "KR"] {
        fonts.load_font_bytes(
            FixtureFont::new(&format!("Noto Sans CJK {tag}"))
                .covering(['骨'])
                .build(),
        );
    }
    for (locale, expected) in [
        ("ja_JP.UTF-8", "JP"),
        ("zh-Hans-HK", "SC"),
        ("zh-Hant-TW", "TC"),
        ("zh_HK", "HK"),
        ("ko-KR", "KR"),
        ("zh-CN", "SC"),
    ] {
        fonts.set_locale(locale);
        assert_eq!(
            family_for(&mut fonts, &styled(&["Article"]), "骨"),
            format!("NotoSansCJK{expected}-Regular")
        );
        assert_eq!(
            family_for(&mut fonts, &styled(&["Article", "Noto Sans CJK JP"]), "骨"),
            "NotoSansCJKJP-Regular"
        );
    }
}

#[test]
fn missing_script_glyphs_prefer_the_script_family_over_alphabetical_scanning() {
    let mut fonts = FontManager::new_without_system_fonts();
    fonts.load_font_bytes(FixtureFont::new("Article").ascii().build());
    fonts.load_font_bytes(
        FixtureFont::new("Alternative")
            .covering(['ก', 'ཀ', 'က'])
            .build(),
    );
    for (family, letter) in [
        ("Leelawadee UI", 'ก'),
        ("Microsoft Himalaya", 'ཀ'),
        ("Myanmar Text", 'က'),
    ] {
        let fixture = FixtureFont::new(family).covering([letter]);
        fonts.load_font_bytes(fixture.build());
        assert_eq!(
            family_for(
                &mut fonts,
                &styled(&["Article", "Missing"]),
                &letter.to_string()
            ),
            fixture.postscript_name()
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_renamed_colour_font_serves_multifamily_styles_except_for_text_presentation() {
    let mut system = FontManager::new();
    let id = system
        .face_for_family("Noto Color Emoji")
        .expect("Noto Color Emoji installed");
    let source = system.entry(id, &TextStyle::default()).unwrap();
    let font = skrifa::FontRef::from_index(source.data(), source.face_index()).unwrap();
    let record = font
        .table_directory()
        .table_records()
        .iter()
        .find(|table| table.tag() == skrifa::Tag::new(b"name"))
        .unwrap();
    let mut bytes = source.data().to_vec();
    let start = record.offset() as usize;
    let names = &mut bytes[start..start + record.length() as usize];
    let strings = u16::from_be_bytes([names[4], names[5]]) as usize;
    for byte in &mut names[strings..] {
        if *byte == b'N' {
            *byte = b'Q';
        }
    }
    let mut fonts = FontManager::new_without_system_fonts();
    for family in ["Article", "Symbols"] {
        fonts.load_font_bytes(
            FixtureFont::new(family)
                .ascii()
                .covering(['❤', '😀'])
                .build(),
        );
    }
    fonts.load_font_bytes(bytes);
    let style = styled(&["Article", "Symbols"]);
    for text in ["😀", "❤️"] {
        assert_eq!(family_for(&mut fonts, &style, text), "QotoColorEmoji");
    }
    assert_eq!(family_for(&mut fonts, &style, "❤︎"), "Article-Regular");
}
