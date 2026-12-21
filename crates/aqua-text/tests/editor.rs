use aqua_core::{PreeditClause, PreeditUnderline};
use aqua_text::{LineMode, TextEditor};

#[test]
fn marked_ranges_follow_whole_graphemes_after_the_existing_text() {
    let mut editor = TextEditor::with_text("x", LineMode::Single);
    editor.move_to_end(false);
    editor.set_styled_composition(
        "a\u{301}😀!",
        2..6,
        &[
            PreeditClause {
                range: 4..usize::MAX,
                underline: PreeditUnderline::Thick,
            },
            PreeditClause {
                range: 1..3,
                underline: PreeditUnderline::Dotted,
            },
            PreeditClause {
                range: 2..3,
                underline: PreeditUnderline::None,
            },
        ],
    );
    assert_eq!(editor.ime_caret(), 8);
    assert_eq!(
        editor.composition_clauses(),
        [
            PreeditClause {
                range: 1..4,
                underline: PreeditUnderline::Dotted
            },
            PreeditClause {
                range: 4..9,
                underline: PreeditUnderline::Thick
            },
        ]
    );
    editor.cancel_composition();
    assert!(editor.composition_clauses().is_empty());
    assert_eq!(editor.display_text(), "x");
}
