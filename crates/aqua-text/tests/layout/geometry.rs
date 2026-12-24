use aqua_text::overflow::OverflowMode;
use aqua_text::{FontManager, LineMode, TextLayout, TextStyle, WrapMode};

fn compare(layout: &TextLayout, source: &str) {
    let indexed = layout.indexed_geometry().expect("expected shaped text");
    for offset in 0..=source.len() + 1 {
        assert_eq!(
            indexed.caret(offset),
            layout.caret(offset),
            "{source:?} at {offset}"
        );
        for end in [0, offset, offset + 1, offset + 5, source.len()] {
            assert_eq!(
                indexed.first_rect(offset..end),
                layout.selection_rects(offset..end).into_iter().next(),
                "first rectangle for {source:?} at {offset}..{end}",
            );
            assert_eq!(
                indexed.selection_rects(offset..end),
                layout.selection_rects(offset..end),
                "{source:?} at {offset}..{end}",
            );
        }
    }
}

#[test]
fn accessible_geometry_matches_carets_and_selections_across_visual_lines_and_clusters() {
    let mut fonts = FontManager::new();
    let style = TextStyle::default();
    let mut layout = TextLayout::new();
    layout.set_line_mode(LineMode::Multi);
    for source in [
        "",
        "\n\n\r\n",
        "  office and affinity\nfile\n",
        "אבג Test العربية 32 🇳🇴 abc אב",
        "אבגדהוזחטיכלמנסעפצקרשת\nأشكال هندسية داخل السطور",
        "office affinity ffi Áde\u{301}laïde\t•\u{200b}x",
        "a\u{301} w👩‍💻w दि 👨🏾‍🚀",
        "Wide\n\n  \ttrailing  \nend",
        "abc\u{2067}דקה\u{2069}xyz",
    ] {
        layout.set_text(source, &style);
        for (width, wrap, pixels) in [
            (None, WrapMode::None, false),
            (Some(45.0), WrapMode::WordOrGlyph, false),
            (Some(28.0), WrapMode::Glyph, true),
        ] {
            layout.set_max_width(width);
            layout.set_wrap(wrap);
            layout.set_pixel_wrap(pixels);
            layout.layout(&mut fonts);
            compare(&layout, source);
        }
    }
}

#[test]
fn indexed_selection_uses_source_offsets_after_masking_and_truncation() {
    let mut fonts = FontManager::new();
    let mut layout = TextLayout::new();
    let source = "Åland 👩‍💻\nReykjavík";
    layout.set_text(source, &TextStyle::default());
    layout.set_mask(Some('•'));
    layout.layout(&mut fonts);
    compare(&layout, source);
    layout.set_mask(None);
    for mode in [OverflowMode::StartEllipsis, OverflowMode::EndEllipsis] {
        layout.layout_single_line_overflow(&mut fonts, 54.0, mode);
        compare(&layout, source);
    }
}
