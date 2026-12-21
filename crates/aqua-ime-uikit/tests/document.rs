use aqua_core::Rect;
use aqua_ime_appkit::model::Session;
use aqua_ime_uikit::document::Excerpt;
use aqua_protocol::{ImeCommand, ImeDocument, ImeGeometry, ImeTraits, Utf16Range};

fn enabled() -> Session {
    let mut session = Session::new();
    let document = ImeDocument {
        window_start: 100,
        text: "a𐐀b".into(),
        selection: Utf16Range::new(101, 103),
        selection_reversed: false,
        total_len: 500,
        area: Rect::from_edges(0.0, 0.0, 64.0, 16.0),
        geometry: ImeGeometry {
            clip: Rect::from_edges(0.0, 0.0, 64.0, 16.0),
            lines: Vec::new(),
        },
        traits: ImeTraits::default(),
    };
    session.command(ImeCommand::Enable(document)).unwrap();
    session
}

#[test]
fn excerpt_uses_local_positions_for_the_visible_utf16_document() {
    let mut session = enabled();
    let excerpt = Excerpt::of(&session);
    assert_eq!(excerpt.length(), 4);
    let selection = session.selected_range().unwrap();
    assert_eq!(excerpt.local(selection.start), 1);
    assert_eq!(excerpt.local(selection.end), 3);
    let shown = excerpt.range(0, usize::MAX);
    assert_eq!(session.attributed_substring(shown).unwrap().0, "a𐐀b");
    session.select(excerpt.range(3, 3));
    assert_eq!(session.selected_range(), Some(Utf16Range::new(103, 103)));
    assert_eq!(excerpt.local(99), 0);
    assert_eq!(excerpt.local(500), 4);
}

#[test]
fn marked_text_replaces_selection_inside_the_excerpt_and_cancel_restores_it() {
    let mut session = enabled();
    session.set_marked_text("😀丁", Utf16Range::new(2, 3), None);
    let excerpt = Excerpt::of(&session);
    assert_eq!(excerpt.length(), 5);
    assert_eq!(excerpt.range(1, 4), session.marked_range().unwrap());
    assert_eq!(excerpt.range(3, 4), session.selected_range().unwrap());
    assert_eq!(
        session.attributed_substring(excerpt.range(0, 5)).unwrap().0,
        "a😀丁b"
    );
    session.command(ImeCommand::CancelComposition).unwrap();
    assert_eq!(Excerpt::of(&session).length(), 4);
    session.command(ImeCommand::Disable).unwrap();
    assert_eq!(Excerpt::of(&session).length(), 0);
}
