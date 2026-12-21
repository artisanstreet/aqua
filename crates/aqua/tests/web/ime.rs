use aqua_core::{ImeEvent as Composition, Rect};
use aqua_protocol::{ImeCommand, ImeDocument, ImeEvent, ImeGeometry, ImeTraits, Utf16Range};

#[path = "../../src/web/ime.rs"]
#[allow(dead_code)]
mod ime;

use ime::{EditSession, FieldState};

fn document(window_start: u32, text: &str, start: u32, end: u32) -> ImeDocument {
    ImeDocument {
        window_start,
        total_len: window_start + text.encode_utf16().count() as u32,
        text: text.to_owned(),
        selection: Utf16Range::new(start, end),
        selection_reversed: false,
        area: Rect::from_edges(0.0, 0.0, 1.0, 1.0),
        geometry: ImeGeometry::UNAVAILABLE,
        traits: ImeTraits::default(),
    }
}

fn field(value: &str, start: u32, end: u32) -> FieldState {
    FieldState {
        value: value.to_owned(),
        selection: Utf16Range::new(start, end),
        reversed: false,
    }
}

fn opened(document: ImeDocument) -> EditSession {
    let mut session = EditSession::default();
    session.command(ImeCommand::Enable(document)).unwrap();
    session
}

fn events(session: &mut EditSession) -> Vec<ImeEvent> {
    let mut out = Vec::new();
    session.drain(&mut out);
    out
}

fn commit(text: &str) -> ImeEvent {
    ImeEvent::Composition(Composition::Commit {
        text: text.to_owned(),
    })
}

fn update(marked: &str, cursor: (usize, usize)) -> ImeEvent {
    ImeEvent::Composition(Composition::Update {
        clauses: Vec::new(),
        marked: marked.to_owned(),
        cursor: Some(cursor),
    })
}

fn replace(start: u32, end: u32, text: &str) -> ImeEvent {
    ImeEvent::Replace {
        range: Utf16Range::new(start, end),
        text: text.to_owned(),
    }
}

fn select(start: u32, end: u32) -> ImeEvent {
    ImeEvent::Select {
        range: Utf16Range::new(start, end),
        reversed: false,
    }
}

#[test]
fn typing_inserts_at_the_caret_and_repeated_letters_stay_there() {
    let mut session = opened(document(0, "aa", 1, 1));
    session.changed(field("aaa", 2, 2));
    assert_eq!(events(&mut session), vec![commit("a")]);

    let mut session = opened(document(0, "hello", 1, 4));
    session.changed(field("hXo", 2, 2));
    assert_eq!(events(&mut session), vec![commit("X")]);
}

#[test]
fn autocorrect_replaces_only_the_corrected_word_and_keeps_the_caret() {
    let mut session = opened(document(100, "say teh word", 108, 108));
    session.changed(field("say the word", 8, 8));
    assert_eq!(
        events(&mut session),
        vec![replace(105, 107, "he"), select(108, 108)]
    );
}

#[test]
fn deleting_an_emoji_removes_both_of_its_halves() {
    let mut session = opened(document(0, "a\u{1F600}\u{1F601}b", 5, 5));
    session.changed(field("a\u{1F600}b", 3, 3));
    assert_eq!(events(&mut session), vec![replace(3, 5, "")]);
}

#[test]
fn a_composition_shows_its_preedit_and_commits_once() {
    let mut session = opened(document(0, "ab", 1, 1));
    session.compose(field("ab", 1, 1), "");
    session.selected(field("ab", 1, 1));
    session.changed(field("aにほb", 1, 1));
    session.selected(field("aにほb", 3, 3));
    session.changed(field("a日本b", 2, 2));
    session.finish(field("a日本b", 3, 3));
    session.changed(field("a日本b", 3, 3));
    assert_eq!(
        events(&mut session),
        vec![
            ImeEvent::Composition(Composition::Start),
            update("にほ", (0, 0)),
            update("にほ", (6, 6)),
            update("日本", (3, 3)),
            commit("日本"),
        ]
    );
}

#[test]
fn recomposing_a_typed_word_replaces_it_instead_of_repeating_it() {
    let mut session = opened(document(0, "say hel", 7, 7));
    session.compose(field("say hel", 7, 7), "hel");
    session.changed(field("say hell", 8, 8));
    session.finish(field("say hell", 8, 8));
    assert_eq!(
        events(&mut session),
        vec![
            select(4, 7),
            ImeEvent::Composition(Composition::Start),
            update("hell", (4, 4)),
            commit("hell"),
        ]
    );
}

#[test]
fn the_field_is_left_alone_while_composing_and_follows_the_app_afterwards() {
    let mut session = opened(document(0, "", 0, 0));
    session.compose(field("", 0, 0), "");
    session.changed(field("ni", 2, 2));
    events(&mut session);
    session
        .command(ImeCommand::Update(document(0, "ni", 2, 2)))
        .unwrap();
    assert_eq!(session.settle(), None);
    session.finish(field("", 0, 0));
    assert_eq!(session.settle(), None);
    assert_eq!(
        events(&mut session),
        vec![ImeEvent::Composition(Composition::Cancel)]
    );
    session
        .command(ImeCommand::Update(document(0, "from app", 4, 4)))
        .unwrap();
    assert_eq!(session.settle(), Some(field("from app", 4, 4)));
    session.selected(field("from app", 4, 4));
    assert_eq!(events(&mut session), Vec::new());
    session.selected(field("from app", 0, 4));
    assert_eq!(events(&mut session), vec![select(0, 4)]);
}

#[test]
fn the_composition_update_previews_text_once_even_before_the_browser_mutates_the_field() {
    let mut session = opened(document(20, "ab", 21, 21));
    session.compose(field("ab", 1, 1), "");
    session.preedit("字".to_owned());
    assert_eq!(
        events(&mut session),
        vec![
            ImeEvent::Composition(Composition::Start),
            update("字", (3, 3))
        ]
    );
    session.before_edit(field("ab", 1, 1));
    session.changed(field("a字b", 2, 2));
    assert!(events(&mut session).is_empty());
    session.end_composition(field("a字b", 2, 2), Some("漢字".to_owned()));
    session.changed(field("a漢字b", 3, 3));
    assert_eq!(events(&mut session), vec![commit("漢字")]);
}

#[test]
fn cancelling_a_composition_on_a_selection_does_not_commit_the_restored_text() {
    let mut session = opened(document(0, "note", 0, 4));
    session.compose(field("note", 0, 4), "note");
    session.preedit("notes".into());
    events(&mut session);
    session.end_composition(field("note", 0, 4), Some(String::new()));
    assert_eq!(
        events(&mut session),
        vec![ImeEvent::Composition(Composition::Cancel), select(0, 4)]
    );
}

#[test]
fn beforeinput_synchronizes_the_replacement_selection_without_a_selectionchange_event() {
    let mut session = opened(document(30, "say teh", 37, 37));
    session.before_edit(field("say teh", 4, 7));
    session.changed(field("say new", 7, 7));
    assert_eq!(events(&mut session), vec![select(34, 37), commit("new")]);
}

#[test]
fn the_browser_finishing_an_edit_already_applied_on_keydown_does_not_repeat_it() {
    let before = field("notes", 5, 5);
    for (value, caret) in [("notes\n", 6), ("note", 4)] {
        let mut session = opened(document(0, "notes", 5, 5));
        session
            .command(ImeCommand::Update(document(0, value, caret, caret)))
            .unwrap();
        session.before_edit(before.clone());
        session.changed(field(value, caret, caret));
        assert!(events(&mut session).is_empty());
    }
}
