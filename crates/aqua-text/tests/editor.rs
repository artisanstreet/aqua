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
