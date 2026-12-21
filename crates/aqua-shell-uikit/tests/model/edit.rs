use aqua_core::EditMenu;
use aqua_shell_uikit::model::edit::{Action, Target};

#[test]
fn the_window_does_not_override_text_input_or_export_a_secret_selection() {
    for command in [Action::Cut, Action::Copy] {
        let selected = |secret| {
            Target::Menu(EditMenu::Field {
                selected: true,
                filled: true,
                secret,
            })
        };
        assert!(command.enabled(selected(false), || false));
        assert!(!command.enabled(selected(true), || false));
        assert!(!command.enabled(Target::TextResponder, || false));
        assert!(command.enabled(Target::Application, || false));
    }
    assert!(Action::Undo.enabled(Target::TextResponder, || false));
    assert!(Action::Redo.enabled(Target::TextResponder, || false));
}

#[test]
fn only_editable_fields_query_the_pasteboard_and_reading_cannot_cut() {
    let reading = Target::Menu(EditMenu::Reading);
    assert!(Action::Copy.enabled(reading, || panic!("unexpected pasteboard query")));
    assert!(!Action::Cut.enabled(reading, || panic!("unexpected pasteboard query")));
    assert!(!Action::Paste.enabled(reading, || panic!("unexpected pasteboard query")));
    let field = Target::Menu(EditMenu::Field {
        selected: false,
        filled: true,
        secret: true,
    });
    assert!(!Action::Paste.enabled(field, || false));
    assert!(Action::Paste.enabled(field, || true));
    assert!(Action::SelectAll.enabled(field, || panic!("unexpected pasteboard query")));
}
