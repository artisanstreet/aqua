use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
use aqua_text::Selection;
use aqua_ui::events::dispatch_input;
use aqua_ui::style::LayoutStyle;
use aqua_ui::tree::{NodeKind, NodeSpec, TextBacking, TextContent, UiTree};

fn press(tree: &mut UiTree, key: Key, modifiers: Modifiers) -> bool {
    dispatch_input(
        tree,
        &InputEvent::KeyDown(KeyEvent {
            key,
            modifiers,
            repeat: false,
        }),
    )
}

fn editor(tree: &UiTree, id: aqua_core::NodeId) -> &aqua_text::TextEditor {
    let NodeKind::Text(content) = &tree.get(id).unwrap().kind else {
        panic!()
    };
    let TextBacking::Editable(editor) = &content.backing else {
        panic!()
    };
    editor
}

#[test]
fn ctrl_paragraph_keys_preserve_column_and_shift_anchor() {
    let mut tree = UiTree::new();
    let id = tree.mount_spec(NodeSpec::new(
        NodeKind::text(TextContent::editable("abcd\nx\nwxyz", true)),
        LayoutStyle::default(),
    ));
    assert!(tree.set_focused(Some(id)));
    tree.edit_text(id, |content| {
        let TextBacking::Editable(editor) = &mut content.backing else {
            panic!()
        };
        editor.set_caret(3);
    });
    let modifiers = Modifiers::CONTROL.union(Modifiers::SHIFT);
    assert!(press(&mut tree, Key::Named(NamedKey::Down), modifiers));
    assert_eq!(editor(&tree, id).selection(), Selection::new(3, 6));
    assert!(press(&mut tree, Key::Named(NamedKey::Down), modifiers));
    assert_eq!(editor(&tree, id).selection(), Selection::new(3, 10));
    assert!(press(
        &mut tree,
        Key::Named(NamedKey::Up),
        Modifiers::CONTROL
    ));
    assert_eq!(editor(&tree, id).selection(), Selection::caret_at(6));
}

#[test]
fn ctrl_word_deletion_and_undo_redo_route_to_editor() {
    let mut tree = UiTree::new();
    let id = tree.mount_spec(NodeSpec::new(
        NodeKind::text(TextContent::editable("hello world", true)),
        LayoutStyle::default(),
    ));
    assert!(tree.set_focused(Some(id)));
    assert!(press(
        &mut tree,
        Key::Named(NamedKey::Right),
        Modifiers::CONTROL
    ));
    assert_eq!(editor(&tree, id).selection().caret, 6);
    assert!(press(
        &mut tree,
        Key::Named(NamedKey::Delete),
        Modifiers::CONTROL
    ));
    assert_eq!(editor(&tree, id).text(), "hello ");
    assert!(press(&mut tree, Key::Char('z'), Modifiers::CONTROL));
    assert_eq!(editor(&tree, id).text(), "hello world");
    assert!(press(&mut tree, Key::Char('y'), Modifiers::CONTROL));
    assert_eq!(editor(&tree, id).text(), "hello ");
}

#[test]
fn replacing_editable_text_from_the_app_is_undone_with_the_keyboard() {
    let mut tree = UiTree::new();
    let id = tree.mount_spec(NodeSpec::new(
        NodeKind::text(TextContent::editable("draft", false)),
        LayoutStyle::default(),
    ));
    assert!(tree.set_focused(Some(id)));
    tree.edit_text(id, |content| {
        let TextBacking::Editable(editor) = &mut content.backing else {
            panic!()
        };
        editor.set_caret(5);
    });
    assert!(tree.set_text(id, "final draft"));
    assert_eq!(editor(&tree, id).selection(), Selection::caret_at(11));
    assert!(press(&mut tree, Key::Char('z'), Modifiers::CONTROL));
    assert_eq!(editor(&tree, id).text(), "draft");
    assert_eq!(editor(&tree, id).selection(), Selection::caret_at(5));
}

#[test]
fn wrapped_arrows_and_pages_follow_the_measured_rows_and_extend_from_the_anchor() {
    use aqua_ui::style::{px, Style};

    let mut tree = UiTree::new();
    let text = "word ".repeat(64);
    let id = tree.mount_spec(NodeSpec::new(
        NodeKind::text(TextContent::editable(text.clone(), true)),
        Style::new()
            .width(px(100.0))
            .height(px(84.0))
            .padding(px(8.0))
            .resolve_layout(),
    ));
    let measurer = aqua_ui::layout::ShapedMeasurer {
        fonts: aqua_text::SharedFonts::new(),
        scale: 2.0,
    };
    tree.compute_layout(aqua_core::Size::new(100.0, 84.0), &measurer)
        .unwrap();
    assert!(tree.set_focused(Some(id)));
    assert!(press(
        &mut tree,
        Key::Named(NamedKey::Down),
        Modifiers::SHIFT
    ));
    let first = editor(&tree, id).selection();
    assert_eq!(first.anchor, 0);
    assert!(first.caret > 0 && first.caret < text.len());
    assert!(press(
        &mut tree,
        Key::Named(NamedKey::PageDown),
        Modifiers::SHIFT
    ));
    let page = editor(&tree, id).selection();
    assert_eq!(page.anchor, 0);
    assert!(page.caret > 2 * first.caret && page.caret < text.len());
    assert!(press(
        &mut tree,
        Key::Named(NamedKey::PageUp),
        Modifiers::SHIFT
    ));
    assert_eq!(editor(&tree, id).selection(), first);
    assert!(press(&mut tree, Key::Named(NamedKey::Up), Modifiers::NONE));
    assert_eq!(editor(&tree, id).selection(), Selection::caret_at(0));
}

#[test]
fn page_keys_count_visible_logical_lines_with_an_unshaped_measurer() {
    use aqua_ui::style::{px, Style};

    let mut tree = UiTree::new();
    let id = tree.mount_spec(NodeSpec::new(
        NodeKind::text(TextContent::editable("aaa\nbbb\nccc\nddd", true)),
        Style::new()
            .height(px(60.0))
            .padding(px(10.0))
            .resolve_layout(),
    ));
    tree.compute_layout(aqua_core::Size::new(180.0, 60.0), &aqua_ui::NaiveMeasurer)
        .unwrap();
    assert!(tree.set_focused(Some(id)));
    assert!(press(
        &mut tree,
        Key::Named(NamedKey::PageDown),
        Modifiers::NONE
    ));
    assert_eq!(editor(&tree, id).selection(), Selection::caret_at(8));
    assert!(press(
        &mut tree,
        Key::Named(NamedKey::PageUp),
        Modifiers::SHIFT
    ));
    assert_eq!(editor(&tree, id).selection(), Selection::new(8, 0));
}
