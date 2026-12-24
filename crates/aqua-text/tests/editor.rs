use aqua_core::EditingConventions;
use aqua_core::{PreeditClause, PreeditUnderline};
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

fn carets(editor: &TextEditor) -> Vec<usize> {
    editor
        .selections()
        .iter()
        .map(|selection| selection.caret)
        .collect()
}

#[test]
fn typing_at_several_cursors_edits_each_and_undoes_as_one_step() {
    let mut editor = TextEditor::with_text("one\ntwo\nthree", LineMode::Multi);
    editor.set_caret(3);
    editor.add_cursor(7);
    editor.add_cursor(13);
    assert_eq!(editor.cursor_count(), 3);
    editor.insert("!");
    editor.insert("?");
    assert_eq!(editor.text(), "one!?\ntwo!?\nthree!?");
    assert_eq!(carets(&editor), vec![5, 11, 19]);
    assert_eq!(editor.undo_len(), 1);
    assert!(editor.undo());
    assert_eq!(editor.text(), "one\ntwo\nthree");
    assert_eq!(carets(&editor), vec![3, 7, 13]);
    assert!(editor.redo());
    assert_eq!(carets(&editor), vec![5, 11, 19]);
}

#[test]
fn deleting_at_several_cursors_merges_cursors_that_meet() {
    let mut editor = TextEditor::with_text("abcdef", LineMode::Single);
    editor.set_caret(2);
    editor.add_cursor(3);
    editor.add_cursor(6);
    assert!(editor.delete_backward());
    assert_eq!(editor.text(), "ade");
    assert_eq!(carets(&editor), vec![1, 3]);
    assert!(editor.delete_backward());
    assert_eq!(editor.text(), "d");
    assert_eq!(carets(&editor), vec![0, 1]);
    assert!(editor.undo());
    assert!(editor.undo());
    assert_eq!(editor.text(), "abcdef");
    assert_eq!(carets(&editor), vec![2, 3, 6]);
}

#[test]
fn several_selections_are_replaced_moved_and_collapsed_together() {
    let mut editor = TextEditor::with_text("cat dog cat", LineMode::Single);
    editor.set_selection(Selection::new(0, 3));
    editor.add_selection(Selection::new(8, 11));
    assert_eq!(editor.selected_texts(), vec!["cat", "cat"]);
    editor.insert("cow");
    assert_eq!(editor.text(), "cow dog cow");
    editor.move_word_left(true);
    assert_eq!(editor.selected_texts(), vec!["cow", "cow"]);
    editor.move_right(false);
    assert_eq!(carets(&editor), vec![3, 11]);
    editor.move_to_end(false);
    assert_eq!(editor.cursor_count(), 1);
    editor.set_caret(0);
    editor.add_cursor(4);
    editor.move_word_right(false);
    editor.move_word_right(false);
    assert_eq!(carets(&editor), vec![8, 11]);
    editor.move_line_boundary(true, false);
    assert_eq!(carets(&editor), vec![11]);
}

#[test]
fn vertical_movement_moves_every_cursor_by_a_line() {
    let mut editor = TextEditor::with_text("abc\ndef\nghi", LineMode::Multi);
    editor.set_caret(1);
    editor.add_cursor(6);
    editor.move_vertical(false, false);
    assert_eq!(carets(&editor), vec![5, 10]);
    assert!(editor.clear_extra_cursors());
    assert_eq!(editor.cursor_count(), 1);
}

#[test]
fn typing_over_adjacent_selections_replaces_each_one() {
    let mut editor = TextEditor::with_text("abcdefg", LineMode::Single);
    editor.set_selection(Selection::new(0, 3));
    editor.add_selection(Selection::new(3, 5));
    assert_eq!(editor.cursor_count(), 2);
    editor.insert("x");
    assert_eq!(editor.text(), "xxfg");
    assert_eq!(carets(&editor), vec![1, 2]);
    assert!(editor.undo());
    assert_eq!(editor.text(), "abcdefg");
    assert_eq!(editor.selected_texts(), vec!["abc", "de"]);
}

#[test]
fn kills_append_only_while_uninterrupted_and_transpose_swaps_before_a_line_end() {
    let mut editor = TextEditor::with_text("ab\ncd\nef", LineMode::Multi);
    editor.set_caret(0);
    assert!(editor.kill_to_paragraph_end());
    assert!(editor.kill_to_paragraph_end());
    assert_eq!(editor.killed_text(), "ab\n");
    editor.move_right(false);
    assert!(editor.kill_to_paragraph_end());
    assert_eq!(editor.killed_text(), "d");
    assert_eq!(editor.text(), "c\nef");
    editor.move_to_end(false);
    assert!(editor.transpose());
    assert_eq!(editor.text(), "c\nfe");
    editor.set_caret(2);
    assert!(!editor.transpose());
    editor.set_caret(0);
    assert!(!editor.transpose());
    assert!(editor.yank());
    assert_eq!(editor.text(), "dc\nfe");
    let mut single = TextEditor::with_text("one", LineMode::Single);
    assert!(!single.open_line());
}

fn wrapped(text: &str) -> (aqua_text::TextLayout, std::sync::Arc<aqua_text::LaidOut>) {
    let mut fonts = aqua_text::FontManager::new();
    let mut layout = aqua_text::TextLayout::new();
    layout.set_text(text, &aqua_text::TextStyle::default());
    layout.set_wrap(aqua_text::WrapMode::Word);
    layout.set_max_width(Some(75.0));
    let laid = layout.layout(&mut fonts);
    (layout, laid)
}

#[test]
fn visual_line_and_page_movement_follow_wrapped_rows_and_keep_the_goal_x() {
    let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa";
    let (layout, laid) = wrapped(text);
    assert!(laid.lines.len() >= 4);
    let row = |editor: &TextEditor| {
        let caret = layout.caret_position(editor.caret_position()).unwrap();
        laid.lines
            .iter()
            .position(|line| line.y_top == caret.y_top)
            .unwrap()
    };
    let mut editor = TextEditor::with_text(text, LineMode::Multi);
    editor.set_caret(2);
    let start_x = layout.caret(2).unwrap().x;
    assert!(editor.move_visual_line(&layout, false, false));
    assert_eq!(row(&editor), 1);
    let below = editor.selection().caret;
    assert!(editor.move_visual_line(&layout, false, true));
    assert_eq!(row(&editor), 2);
    assert_eq!(editor.selection().anchor, below);
    assert!(editor.move_visual_line(&layout, true, false));
    assert!(editor.move_visual_line(&layout, true, false));
    assert_eq!(editor.selection(), Selection::caret_at(2));
    let height = laid.lines[0].height;
    assert!(editor.move_page(&layout, false, false, height * 3.0));
    assert_eq!(row(&editor), 3);
    let x = layout.caret_position(editor.caret_position()).unwrap().x;
    assert!((x - start_x).abs() < laid.lines[3].height);
    assert!(editor.move_page(&layout, true, false, height * 10.0));
    assert_eq!(row(&editor), 0);
}

#[test]
fn visual_line_movement_moves_every_cursor() {
    let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa";
    let (layout, laid) = wrapped(text);
    let mut editor = TextEditor::with_text(text, LineMode::Multi);
    editor.set_caret(laid.lines[0].display_range.start);
    editor.add_cursor(laid.lines[1].display_range.start);
    assert!(editor.move_visual_line(&layout, false, false));
    let starts: Vec<usize> = laid.lines[1..3]
        .iter()
        .map(|line| line.display_range.start)
        .collect();
    assert_eq!(carets(&editor), starts);
    editor.move_lines(true, false, 5);
    assert_eq!(carets(&editor), vec![0]);
}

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

#[test]
fn typing_resets_the_horizontal_goal_and_short_pages_move_at_least_one_row() {
    let mut editor = TextEditor::with_text("aaa\na\naaa", LineMode::Multi);
    let (layout, _) = wrapped(editor.text());
    assert!(editor.move_visual_line(&layout, false, false));
    assert_eq!(editor.selection(), Selection::caret_at(4));
    editor.insert("a");
    let (updated, _) = wrapped(editor.text());
    assert!(editor.move_visual_line(&updated, false, false));
    assert_eq!(editor.selection(), Selection::caret_at(8));
    assert!(editor.move_page(&updated, true, false, 1.0));
    assert_eq!(editor.selection(), Selection::caret_at(5));
}
