use aqua_text::{FontManager, LineMode, TextAlign, TextLayout, TextStyle, WrapMode};
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
use wasm_bindgen_test::wasm_bindgen_test as test;

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

fn layout(
    text: &str,
    width: Option<f32>,
    align: TextAlign,
) -> (TextLayout, std::sync::Arc<aqua_text::LaidOut>) {
    let mut fonts = FontManager::new();
    let mut layout = TextLayout::new();
    layout.set_line_mode(LineMode::Multi);
    layout.set_wrap(WrapMode::Word);
    layout.set_align(align);
    layout.set_max_width(width);
    layout.set_text(text, &TextStyle::default());
    let laid = layout.layout(&mut fonts);
    (layout, laid)
}

#[test]
fn hebrew_run_inside_latin_paragraph_is_reordered_visually() {
    let text = "abc \u{5d0}\u{5d1}\u{5d2} def";
    let (_, laid) = layout(text, None, TextAlign::Start);
    let glyphs = &laid.lines[0].glyphs;
    let x_of = |byte: usize| {
        glyphs
            .iter()
            .find(|glyph| glyph.display_byte_start == byte)
            .map(|glyph| glyph.x)
            .unwrap()
    };
    let first = text.find('\u{5d0}').unwrap();
    let last = text.find('\u{5d2}').unwrap();
    assert!(x_of(last) < x_of(first));
    assert!(x_of(0) < x_of(last));
    assert!(x_of(first) < x_of(text.find("def").unwrap()));
    assert!(glyphs.iter().any(|glyph| glyph.bidi_level % 2 == 1));
}

#[test]
fn alignment_moves_lines_inside_the_constraint() {
    let text = "alpha beta\ngamma";
    let (_, start) = layout(text, Some(300.0), TextAlign::Start);
    let (_, center) = layout(text, Some(300.0), TextAlign::Center);
    let (_, right) = layout(text, Some(300.0), TextAlign::Right);
    let first_x = |laid: &aqua_text::LaidOut, line: usize| laid.lines[line].glyphs[0].x;
    assert_eq!(first_x(&start, 0), 0.0);
    assert!(start.lines.len() >= 2);
    for (line, laid) in start.lines.iter().enumerate().take(2) {
        let width = laid.width;
        assert!((first_x(&center, line) - (300.0 - width) / 2.0).abs() < 0.01);
        assert!((first_x(&right, line) - (300.0 - width)).abs() < 0.01);
    }
}

#[test]
fn justify_fills_wrapped_lines_but_not_the_last() {
    let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa";
    let (_, laid) = layout(text, Some(160.0), TextAlign::Justify);
    assert!(laid.lines.len() > 2);
    for line in &laid.lines[..laid.lines.len() - 1] {
        let right = line.glyphs.iter().map(|g| g.x + g.w).fold(0.0, f32::max);
        let trailing: f32 = line
            .glyphs
            .iter()
            .rev()
            .take_while(|g| {
                text[g.display_byte_start..g.display_byte_end]
                    .trim()
                    .is_empty()
            })
            .map(|g| g.w)
            .sum();
        assert!(
            (right - trailing - 160.0).abs() < 1.0,
            "line right edge {right} trailing {trailing}"
        );
    }
    let last = laid.lines.last().unwrap();
    assert!(last.width < 160.0);
}

#[test]
fn tabs_land_on_multiples_of_eight_spaces() {
    let mut fonts = FontManager::new();
    for letter_spacing_em in [None, Some(0.125), Some(-0.03125)] {
        for scale in [1.0, 1.25, 2.0] {
            let style = TextStyle {
                letter_spacing_em,
                ..TextStyle::default()
            };
            let mut text = TextLayout::new();
            text.set_line_mode(LineMode::Multi);
            text.set_scale(scale);
            text.set_text("        x\na\tb\n\tc\n\t\td", &style);
            let laid = text.layout(&mut fonts);
            let last_x = |line: usize| laid.lines[line].glyphs.last().unwrap().x;
            let stop = last_x(0);
            for (line, expected) in [(1, stop), (2, stop), (3, 2.0 * stop)] {
                let x = last_x(line);
                assert!(
                    (x - expected).abs() < 0.01,
                    "line {line} with tracking {letter_spacing_em:?} at {scale}x reached {x}, expected {expected}"
                );
            }
        }
    }
}

#[test]
fn a_tab_paints_blank_and_selects_one_character_through_the_next_stop() {
    let (layout, laid) = layout("\t next", None, TextAlign::Start);
    let tab = &laid.lines[0].glyphs[0];
    let space = &laid.lines[0].glyphs[1];
    assert_eq!(
        tab.glyph_id, space.glyph_id,
        "a tab must not draw a missing character"
    );
    assert_eq!(tab.src_byte_start..tab.src_byte_end, 0..1);
    let selection = layout.selection_rects(0..1);
    assert_eq!(selection.len(), 1);
    assert!((selection[0].w - space.x).abs() < 0.01);
    assert!(selection[0].w > space.w);
}

#[test]
fn changing_only_the_width_does_not_reshape() {
    let mut fonts = FontManager::new();
    let mut layout = TextLayout::new();
    layout.set_line_mode(LineMode::Multi);
    layout.set_text("alpha beta gamma delta epsilon zeta", &TextStyle::default());
    layout.set_max_width(Some(400.0));
    let wide = layout.layout(&mut fonts);
    assert_eq!(layout.reshape_count(), 1);
    layout.set_max_width(Some(90.0));
    let narrow = layout.layout(&mut fonts);
    assert_eq!(layout.reshape_count(), 1);
    assert!(narrow.lines.len() > wide.lines.len());
    layout.set_align(TextAlign::Right);
    layout.layout(&mut fonts);
    assert_eq!(layout.reshape_count(), 1);
    layout.set_scale(2.0);
    layout.layout(&mut fonts);
    assert_eq!(layout.reshape_count(), 2);
}

#[test]
fn trailing_newline_yields_an_empty_final_line_with_line_height() {
    let (_, laid) = layout("one\n", None, TextAlign::Start);
    assert_eq!(laid.lines.len(), 2);
    assert!(laid.lines[1].glyphs.is_empty());
    assert!(laid.lines[1].height > 0.0);
    assert!(laid.lines[1].y_top >= laid.lines[0].y_top + laid.lines[0].height - 0.001);
}
