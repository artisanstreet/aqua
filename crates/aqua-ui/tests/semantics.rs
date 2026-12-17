use aqua_core::Role;
use aqua_ui::{
    style::LayoutStyle,
    tree::{NodeKind, NodeSemantics, NodeSpec, TextBacking, TextContent, UiTree},
};

#[test]
fn placeholder_names_the_field_without_entering_its_editable_value() {
    let mut tree = UiTree::new();
    let mut text = TextContent::editable("", false);
    text.placeholder = "Search".to_owned();
    let node = tree.mount_spec(NodeSpec::new(NodeKind::text(text), LayoutStyle::default()));
    tree.set_semantics(
        node,
        NodeSemantics {
            role: Role::TextField,
            ..NodeSemantics::default()
        },
    );
    let semantics = || {
        tree.emit_semantics()
            .into_iter()
            .find(|value| value.node == node)
            .unwrap()
    };
    assert_eq!(semantics().value_text.as_deref(), Some(""));
    tree.edit_text(node, |text| text.insert_at_caret("query"));
    let typed = tree
        .emit_semantics()
        .into_iter()
        .find(|value| value.node == node)
        .unwrap();
    assert_eq!(typed.value_text.as_deref(), Some("query"));
    assert_eq!(typed.label, "Search");
    tree.edit_text(node, |text| {
        if let TextBacking::Editable(editor) = &mut text.backing {
            editor.undo();
        }
    });
    let undone = tree
        .emit_semantics()
        .into_iter()
        .find(|value| value.node == node)
        .unwrap();
    assert_eq!(undone.value_text.as_deref(), Some(""));
    assert_eq!(undone.label, "Search");
}

mod scoped {
    use aqua_core::{LiveRegion, NumericRangeSemantics, Role, SemanticNode};
    use aqua_reactive::Runtime;
    use aqua_ui::binding::View;
    use aqua_ui::element::ui::Text;
    use aqua_ui::element::{Container, Element};
    use aqua_ui::events::{focus_next, focus_prev};
    use aqua_ui::tree::UiTree;

    fn button(label: &'static str) -> Element {
        Container::new()
            .build()
            .with_key(label)
            .role(Role::Button)
            .aria_label(label)
            .focusable(true)
    }

    fn named<'a>(nodes: &'a [SemanticNode], label: &str) -> Option<&'a SemanticNode> {
        nodes.iter().find(|node| node.label == label)
    }

    fn render(view: &mut View, tree: &mut UiTree, content: Element) {
        view.set_content(tree, vec![content]).unwrap();
        tree.drain_commands();
    }

    fn page(search: bool) -> Element {
        let mut root = Container::new()
            .child(button("Workspace"))
            .child(button("Sidebar"));
        if search {
            root = root.child(
                Container::new()
                    .child(button("Query"))
                    .child(button("Result"))
                    .build()
                    .with_key("search")
                    .role(Role::Dialog)
                    .aria_label("Search")
                    .modal_scope(),
            );
        }
        root.build()
    }

    #[test]
    fn a_modal_scope_hides_the_background_traps_tab_and_restores_focus() {
        let runtime = Runtime::new();
        let mut tree = UiTree::new();
        let mut view = View::new(runtime.create_scope(), tree.command_sink());
        render(&mut view, &mut tree, page(false));
        let workspace = named(&tree.emit_semantics(), "Workspace").unwrap().node;
        assert!(tree.set_focused(Some(workspace)));

        render(&mut view, &mut tree, page(true));
        let nodes = tree.emit_semantics();
        assert!(named(&nodes, "Workspace").is_none());
        assert!(named(&nodes, "Sidebar").is_none());
        assert!(named(&nodes, "Search").unwrap().modal);
        let query = named(&nodes, "Query").unwrap().node;
        let result = named(&nodes, "Result").unwrap().node;
        assert!(nodes.iter().all(|node| !node.children.contains(&workspace)));

        assert!(tree.set_focused(Some(query)));
        assert_eq!(focus_next(&mut tree), Some(result));
        assert_eq!(focus_next(&mut tree), Some(query));
        assert_eq!(focus_prev(&mut tree), Some(result));

        render(&mut view, &mut tree, page(false));
        assert_eq!(tree.focused(), Some(workspace));
        assert!(named(&tree.emit_semantics(), "Sidebar").is_some());
    }

    #[test]
    fn tab_from_focus_left_behind_a_modal_enters_the_modal() {
        let runtime = Runtime::new();
        let mut tree = UiTree::new();
        let mut view = View::new(runtime.create_scope(), tree.command_sink());
        render(&mut view, &mut tree, page(false));
        let workspace = named(&tree.emit_semantics(), "Workspace").unwrap().node;

        for (step, expected) in [
            (focus_next as fn(&mut UiTree) -> _, "Query"),
            (focus_prev, "Result"),
        ] {
            render(&mut view, &mut tree, page(false));
            assert!(tree.set_focused(Some(workspace)));
            render(&mut view, &mut tree, page(true));
            let target = named(&tree.emit_semantics(), expected).unwrap().node;
            assert_eq!(step(&mut tree), Some(target));
        }
    }

    #[test]
    fn content_metadata_reaches_the_semantic_tree() {
        let runtime = Runtime::new();
        let mut tree = UiTree::new();
        let mut view = View::new(runtime.create_scope(), tree.command_sink());
        let content = || {
            Container::new()
                .child(
                    Text::builder()
                        .arg("Streaming answer")
                        .build()
                        .aria_live(LiveRegion::Polite)
                        .aria_busy(true)
                        .aria_language("nb"),
                )
                .child(
                    Container::new()
                        .child(Text::builder().arg("reel digits").build())
                        .build()
                        .aria_hidden(),
                )
                .child(
                    Container::new()
                        .build()
                        .role(Role::Slider)
                        .aria_label("Threshold")
                        .aria_range(NumericRangeSemantics {
                            min: 0.0,
                            max: 10.0,
                            value: 4.0,
                            step: 1.0,
                        }),
                )
                .child(
                    Container::new()
                        .build()
                        .role(Role::Group)
                        .aria_label("Chart series")
                        .focusable(true),
                )
                .child(button("Model"))
                .child(
                    Container::new()
                        .build()
                        .role(Role::Option)
                        .aria_label("Second")
                        .aria_active_descendant(),
                )
                .build()
        };
        render(&mut view, &mut tree, content());
        let nodes = tree.emit_semantics();
        let answer = named(&nodes, "Streaming answer").unwrap();
        assert_eq!(answer.live, Some(LiveRegion::Polite));
        assert!(answer.busy);
        assert_eq!(answer.language.as_deref(), Some("nb"));
        assert!(named(&nodes, "reel digits").is_none());
        assert_eq!(
            named(&nodes, "Threshold").unwrap().numeric_range,
            Some(NumericRangeSemantics {
                min: 0.0,
                max: 10.0,
                value: 4.0,
                step: 1.0,
            })
        );
        assert!(named(&nodes, "Chart series").unwrap().focusable);
        let model = named(&nodes, "Model").unwrap().node;
        let second = named(&nodes, "Second").unwrap().node;
        assert_eq!(named(&nodes, "Model").unwrap().active_descendant, None);
        assert!(tree.set_focused(Some(model)));
        assert_eq!(
            named(&tree.emit_semantics(), "Model")
                .unwrap()
                .active_descendant,
            Some(second)
        );
    }

    #[test]
    fn focus_returns_when_its_hidden_subtree_is_shown_again_unless_it_moved_on() {
        let runtime = Runtime::new();
        let mut tree = UiTree::new();
        let mut view = View::new(runtime.create_scope(), tree.command_sink());
        let build = |hidden: bool, row: bool| {
            let list = Container::new()
                .children(row.then(|| button("Row")))
                .build()
                .with_key("list")
                .aria_label("List")
                .focusable(true);
            Container::new()
                .child(button("Elsewhere"))
                .child(if hidden { list.aria_hidden() } else { list })
                .build()
        };
        let node = |tree: &UiTree, name: &str| named(&tree.emit_semantics(), name).unwrap().node;

        render(&mut view, &mut tree, build(false, true));
        let row = node(&tree, "Row");
        let list = node(&tree, "List");
        assert!(tree.set_focused(Some(row)));
        render(&mut view, &mut tree, build(true, true));
        assert_eq!(tree.focused(), None);
        render(&mut view, &mut tree, build(false, true));
        assert_eq!(tree.focused(), Some(row));

        render(&mut view, &mut tree, build(true, true));
        render(&mut view, &mut tree, build(true, false));
        render(&mut view, &mut tree, build(false, false));
        assert_eq!(tree.focused(), Some(list));

        render(&mut view, &mut tree, build(true, false));
        let elsewhere = node(&tree, "Elsewhere");
        assert!(tree.set_focused(Some(elsewhere)));
        render(&mut view, &mut tree, build(false, false));
        assert_eq!(tree.focused(), Some(elsewhere));
    }

    #[test]
    fn aria_hidden_subtree_is_excluded_from_focus_and_clears_focus_when_hidden() {
        let runtime = Runtime::new();
        let mut tree = UiTree::new();
        let mut view = View::new(runtime.create_scope(), tree.command_sink());
        let build = |hide_middle: bool| {
            let mut middle = Container::new()
                .child(button("HiddenChild"))
                .build()
                .with_key("middle");
            if hide_middle {
                middle = middle.aria_hidden();
            }
            Container::new()
                .child(button("First"))
                .child(middle)
                .child(button("Last"))
                .build()
        };

        render(&mut view, &mut tree, build(false));
        let nodes = tree.emit_semantics();
        let first = named(&nodes, "First").unwrap().node;
        let hidden_child = named(&nodes, "HiddenChild").unwrap().node;
        let last = named(&nodes, "Last").unwrap().node;

        assert!(tree.set_focused(Some(hidden_child)));
        assert_eq!(tree.focused(), Some(hidden_child));

        render(&mut view, &mut tree, build(true));
        assert_eq!(tree.focused(), None);
        assert!(named(&tree.emit_semantics(), "HiddenChild").is_none());
        assert!(!tree.set_focused(Some(hidden_child)));
        assert_eq!(focus_next(&mut tree), Some(first));
        assert_eq!(focus_next(&mut tree), Some(last));
        assert_eq!(focus_next(&mut tree), Some(first));
        assert_eq!(focus_prev(&mut tree), Some(last));
    }

    #[test]
    fn checkbox_emits_checked_state_for_both_true_and_false() {
        use aqua_ui::element::ui::Checkbox;

        let runtime = Runtime::new();
        let mut tree = UiTree::new();
        let mut view = View::new(runtime.create_scope(), tree.command_sink());
        render(
            &mut view,
            &mut tree,
            Container::new()
                .child(Checkbox::builder().label("Enabled").checked(true).build())
                .child(Checkbox::builder().label("Disabled").checked(false).build())
                .build(),
        );
        let nodes = tree.emit_semantics();
        let on = named(&nodes, "Enabled").unwrap();
        assert_eq!(on.role, Role::Checkbox);
        assert_eq!(on.checked, Some(true));
        let off = named(&nodes, "Disabled").unwrap();
        assert_eq!(off.role, Role::Checkbox);
        assert_eq!(off.checked, Some(false));
    }

    #[test]
    fn heading_role_derives_level_and_allows_explicit_override() {
        let runtime = Runtime::new();
        let mut tree = UiTree::new();
        let mut view = View::new(runtime.create_scope(), tree.command_sink());
        render(
            &mut view,
            &mut tree,
            Container::new()
                .child(
                    Text::builder()
                        .arg("Section")
                        .build()
                        .role(Role::Heading(2)),
                )
                .child(
                    Text::builder()
                        .arg("Override")
                        .build()
                        .role(Role::Heading(2))
                        .aria_level(4),
                )
                .build(),
        );
        let nodes = tree.emit_semantics();
        let section = named(&nodes, "Section").unwrap();
        assert_eq!(section.role, Role::Heading(2));
        assert_eq!(section.level, Some(2));
        let overridden = named(&nodes, "Override").unwrap();
        assert_eq!(overridden.role, Role::Heading(2));
        assert_eq!(overridden.level, Some(4));
    }

    #[test]
    fn combobox_and_option_derive_labels_from_child_text() {
        use aqua_ui::controls::SelectOption;
        use aqua_ui::element::ui::Dropdown;

        let runtime = Runtime::new();
        let mut tree = UiTree::new();
        let mut view = View::new(runtime.create_scope(), tree.command_sink());
        render(
            &mut view,
            &mut tree,
            Container::new()
                .child(
                    Dropdown::new("Engine")
                        .options(vec![SelectOption::new("a", "Alpha")])
                        .selected(0)
                        .build(),
                )
                .child(
                    Container::new()
                        .child(Text::builder().arg("Choice One").build())
                        .build()
                        .role(Role::Option),
                )
                .build(),
        );
        let nodes = tree.emit_semantics();
        let combo = nodes
            .iter()
            .find(|node| node.role == Role::ComboBox)
            .unwrap();
        assert_eq!(combo.label, "Alpha");
        let option = nodes.iter().find(|node| node.role == Role::Option).unwrap();
        assert_eq!(option.label, "Choice One");
    }

    #[test]
    fn interaction_semantics_mutations_bump_access_revision() {
        use aqua_ui::tree::interaction::{InteractionCommand, InteractionSemantic};

        let runtime = Runtime::new();
        let mut tree = UiTree::new();
        let mut view = View::new(runtime.create_scope(), tree.command_sink());
        render(
            &mut view,
            &mut tree,
            Container::new()
                .child(
                    Container::new()
                        .build()
                        .role(Role::Checkbox)
                        .aria_label("Toggle")
                        .aria_checked(false)
                        .aria_expanded(false)
                        .aria_level(2),
                )
                .build(),
        );
        let node = named(&tree.emit_semantics(), "Toggle").unwrap().node;
        for semantic in [
            InteractionSemantic::Checked(Some(true)),
            InteractionSemantic::Expanded(Some(true)),
            InteractionSemantic::Level(Some(3)),
        ] {
            let before = tree.access_revision();
            tree.command_sink()
                .interaction(InteractionCommand::Semantics {
                    node,
                    value: semantic,
                });
            tree.drain_commands();
            assert_ne!(tree.access_revision(), before);
        }
    }

    #[test]
    fn tabs_keyboard_navigation_skips_disabled_tabs_and_preserves_single_enabled_tab() {
        use std::cell::RefCell;
        use std::rc::Rc;

        use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
        use aqua_ui::controls::{dispatch, Control};
        use aqua_ui::element::ui::Tabs;

        let key = |named: NamedKey| {
            InputEvent::KeyDown(KeyEvent {
                key: Key::Named(named),
                modifiers: Modifiers::NONE,
                repeat: false,
            })
        };

        let runtime = Runtime::new();
        let mut tree = UiTree::new();
        let mut view = View::new(runtime.create_scope(), tree.command_sink());
        let selected = Rc::new(RefCell::new(Vec::new()));
        let recorded = selected.clone();
        render(
            &mut view,
            &mut tree,
            Tabs::new()
                .tabs(vec![
                    "First".into(),
                    "Second".into(),
                    "Third".into(),
                    "Fourth".into(),
                ])
                .on_select(move |index| recorded.borrow_mut().push(index))
                .build(),
        );
        let tabs = tree
            .traverse()
            .into_iter()
            .find(|node| matches!(tree.control(*node), Some(Control::Tabs(_))))
            .unwrap();
        let children = tree.get(tabs).unwrap().children.clone();
        tree.get_mut(children[0]).unwrap().semantics.disabled = true;
        tree.get_mut(children[2]).unwrap().semantics.disabled = true;
        tree.get_mut(children[1]).unwrap().tab_index = 0;
        tree.get_mut(children[0]).unwrap().tab_index = -1;
        assert!(tree.set_focused(Some(children[1])));

        let rev_before = tree.access_revision();
        assert!(dispatch(&mut tree, &key(NamedKey::Right)));
        assert_eq!(tree.focused(), Some(children[3]));
        assert_eq!(tree.get(children[3]).unwrap().tab_index, 0);
        assert_eq!(tree.get(children[1]).unwrap().tab_index, -1);
        assert_ne!(tree.access_revision(), rev_before);

        assert!(dispatch(&mut tree, &key(NamedKey::Home)));
        assert_eq!(tree.focused(), Some(children[1]));
        assert_eq!(tree.get(children[1]).unwrap().tab_index, 0);

        assert!(dispatch(&mut tree, &key(NamedKey::End)));
        assert_eq!(tree.focused(), Some(children[3]));
        assert_eq!(tree.get(children[3]).unwrap().tab_index, 0);

        assert!(dispatch(&mut tree, &key(NamedKey::Left)));
        assert_eq!(tree.focused(), Some(children[1]));
        assert_eq!(*selected.borrow(), vec![3, 1, 3, 1]);

        // Disable the only other enabled tab so only children[1] remains enabled.
        tree.get_mut(children[3]).unwrap().semantics.disabled = true;
        selected.borrow_mut().clear();
        for nav in [
            NamedKey::Right,
            NamedKey::Left,
            NamedKey::Home,
            NamedKey::End,
        ] {
            assert!(dispatch(&mut tree, &key(nav)));
            assert_eq!(tree.focused(), Some(children[1]));
            assert_eq!(tree.get(children[1]).unwrap().tab_index, 0);
        }
        assert!(selected.borrow().is_empty());
    }
}
