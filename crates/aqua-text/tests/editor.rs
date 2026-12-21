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
fn a_projected_composition_can_be_cancelled_or_committed_without_inserting_it_twice() {
    let mut editor = TextEditor::with_text("hi", LineMode::Multi);
    editor.set_caret(2);
    let marked = |editor: &mut TextEditor| {
        assert!(editor.set_external_projection("hi字", Selection::caret_at(5), Some(2..5)));
    };
    marked(&mut editor);
    assert!(editor.cancel_composition());
    assert_eq!(editor.text(), "hi");
    assert_eq!(editor.selection(), Selection::caret_at(2));
    assert!(!editor.can_undo());
    marked(&mut editor);
    assert!(editor.commit_composition());
    assert_eq!(editor.text(), "hi字");
    assert!(editor.undo());
    assert_eq!(editor.text(), "hi");
    assert_eq!(editor.selection(), Selection::caret_at(2));
    assert!(editor.redo());
    assert_eq!(editor.text(), "hi字");
}

#[test]
fn switching_to_single_line_folds_line_breaks_present_only_in_history() {
    let mut editor = TextEditor::with_text("a\nb", LineMode::Multi);
    editor.set_caret(1);
    assert!(editor.delete_forward());
    editor.insert("\n");
    assert!(editor.undo());
    assert_eq!(editor.text(), "ab");
    editor.set_line_mode(LineMode::Single);
    assert!(editor.undo());
    assert_eq!(editor.text(), "a b");
    assert!(editor.redo());
    assert_eq!(editor.text(), "ab");
    assert!(editor.redo());
    assert_eq!(editor.text(), "a b");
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

#[test]
fn redoing_edits_respects_a_reduced_undo_depth() {
    let mut editor = TextEditor::new(LineMode::Multi);
    for text in ["a ", "b ", "c "] {
        editor.insert(text);
    }
    for _ in 0..3 {
        assert!(editor.undo());
    }
    editor.set_undo_depth(aqua_text::UndoDepth::Limited(
        std::num::NonZeroUsize::new(1).unwrap(),
    ));
    for _ in 0..3 {
        assert!(editor.redo());
    }
    assert!(editor.undo());
    assert_eq!(editor.text(), "a b ");
    assert!(!editor.undo());
}

#[test]
fn undo_depth_bounds_disables_or_lifts_the_history_limit() {
    use aqua_text::UndoDepth;
    let type_words = |editor: &mut TextEditor, count: usize| {
        for _ in 0..count {
            editor.insert("w ");
        }
    };
    let mut limited = TextEditor::new(LineMode::Single);
    limited.set_undo_depth(UndoDepth::Limited(std::num::NonZeroUsize::new(2).unwrap()));
    type_words(&mut limited, 5);
    assert_eq!(limited.undo_len(), 2);
    while limited.undo() {}
    assert_eq!(limited.text(), "w w w ");
    let mut disabled = TextEditor::new(LineMode::Single);
    disabled.set_undo_depth(UndoDepth::Disabled);
    type_words(&mut disabled, 3);
    assert!(!disabled.undo());
    let mut unlimited = TextEditor::new(LineMode::Single);
    unlimited.set_undo_depth(UndoDepth::Unlimited);
    type_words(&mut unlimited, 150);
    assert_eq!(unlimited.undo_len(), 150);
    let mut default = TextEditor::new(LineMode::Single);
    type_words(&mut default, 150);
    assert_eq!(default.undo_len(), 100);
}
