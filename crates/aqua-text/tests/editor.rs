use aqua_core::EditingConventions;
use aqua_text::{LineMode, Selection, TextEditor};

#[test]
fn mac_conventions_move_and_delete_forward_to_word_ends() {
    let mut editor = TextEditor::with_text("hello brave world", LineMode::Single);
    editor.set_conventions(EditingConventions::Mac);
    editor.set_caret(0);
    editor.move_word_right(false);
    assert_eq!(editor.selection(), Selection::caret_at(5));
    editor.move_word_right(true);
    assert_eq!(editor.selection(), Selection::new(5, 11));
    editor.set_caret(5);
    assert!(editor.delete_word_forward());
    assert_eq!(editor.text(), "hello world");
    editor.set_conventions(EditingConventions::Pc);
    editor.set_caret(0);
    editor.move_word_right(false);
    assert_eq!(editor.selection(), Selection::caret_at(6));
}

#[test]
fn set_text_is_one_undoable_step_that_keeps_the_caret_beside_its_text() {
    let mut editor = TextEditor::with_text("hello world", LineMode::Single);
    assert!(!editor.can_undo());
    editor.set_caret(8);
    editor.set_text("hello brave world");
    assert_eq!(editor.selection(), Selection::caret_at(14));
    editor.set_text("hello brave world");
    assert_eq!(editor.undo_len(), 1);
    assert_eq!(editor.selection(), Selection::caret_at(14));
    editor.set_caret(2);
    editor.set_text("HELLO brave world");
    assert_eq!(editor.selection(), Selection::caret_at(5));
    assert!(editor.undo());
    assert_eq!(editor.text(), "hello brave world");
    assert_eq!(editor.selection(), Selection::caret_at(2));
    assert!(editor.undo());
    assert_eq!(editor.text(), "hello world");
    assert_eq!(editor.selection(), Selection::caret_at(8));
    assert!(editor.redo());
    assert_eq!(editor.text(), "hello brave world");
}

#[test]
fn external_projections_record_typing_and_finished_compositions() {
    let mut editor = TextEditor::with_text("", LineMode::Single);
    for (text, caret) in [("h", 1), ("hi", 2), ("hi ", 3)] {
        assert!(editor.set_external_projection(text, Selection::caret_at(caret), None));
    }
    assert_eq!(editor.undo_len(), 1);
    let kana = "\u{304b}";
    let kanji = "\u{6f22}";
    let marked = format!("hi {kana}");
    assert!(editor.set_external_projection(
        &marked,
        Selection::caret_at(marked.len()),
        Some(3..marked.len())
    ));
    assert_eq!(editor.undo_len(), 1);
    let committed = format!("hi {kanji}");
    assert!(editor.set_external_projection(&committed, Selection::caret_at(committed.len()), None));
    assert_eq!(editor.undo_len(), 2);
    assert!(editor.undo());
    assert_eq!(editor.text(), "hi ");
    assert_eq!(editor.selection(), Selection::caret_at(3));
    assert!(editor.undo());
    assert_eq!(editor.text(), "");
}

#[test]
fn folding_to_a_single_line_keeps_history_without_restoring_newlines() {
    let mut editor = TextEditor::new(LineMode::Multi);
    editor.insert("a\nb");
    editor.insert(" c");
    editor.set_line_mode(LineMode::Single);
    assert_eq!(editor.text(), "a b c");
    assert_eq!(editor.selection(), Selection::caret_at(5));
    assert!(editor.undo());
    assert_eq!(editor.text(), "a b");
    assert!(editor.undo());
    assert_eq!(editor.text(), "");
    assert!(editor.redo());
    assert_eq!(editor.text(), "a b");
}
