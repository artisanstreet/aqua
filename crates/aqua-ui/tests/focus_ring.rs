use aqua_core::{
    DisplayItem, InputEvent, Key, KeyEvent, Modifiers, NamedKey, NodeId, Oklch, Point,
    PointerButton, PointerDetail, PointerEvent, PointerKind, Size,
};
use aqua_reactive::Runtime;
use aqua_ui::binding::{MountError, View};
use aqua_ui::controls::SelectOption;
use aqua_ui::element::ui::{
    Button, Checkbox, Container, Dropdown, ResizeHandle, Slider, Tabs, Text,
};
use aqua_ui::element::LowerError;
use aqua_ui::input::route_input;
use aqua_ui::layout::NaiveMeasurer;
use aqua_ui::style::{px, Axis, FocusRing, Style};
use aqua_ui::tree::{BoxContent, NodeKind, NodeSpec, UiTree};

fn tab_key() -> KeyEvent {
    KeyEvent {
        key: Key::Named(NamedKey::Tab),
        modifiers: Modifiers::NONE,
        repeat: false,
    }
}

fn dispatch_tab(tree: &mut UiTree) {
    let key = tab_key();
    route_input(tree, &InputEvent::KeyDown(key), |_, _| true);
    aqua_ui::events::dispatch_key(tree, &key);
    tree.drain_commands();
}

fn pointer_move(position: Point) -> InputEvent {
    InputEvent::PointerMove(PointerEvent {
        position,
        kind: PointerKind::Mouse,
        contact: 0,
        buttons: 0,
        detail: PointerDetail::NOT_REPORTED,
    })
}

fn pointer_down(position: Point) -> InputEvent {
    InputEvent::PointerDown(
        PointerEvent {
            position,
            kind: PointerKind::Mouse,
            contact: 0,
            buttons: 1,
            detail: PointerDetail::NOT_REPORTED,
        },
        PointerButton::Primary,
    )
}

fn has_theme_ring(items: &[(NodeId, DisplayItem)], target: NodeId, encoded: bool) -> bool {
    let ring = aqua_ui::theme::ControlTheme::Dark.focus_ring();
    items.iter().any(|(node, item)| {
        *node == target
            && match item {
                DisplayItem::Quad {
                    border_widths,
                    border_color,
                    ..
                } if encoded => {
                    *border_widths == aqua_core::Insets::uniform(ring.width)
                        && *border_color == ring.color
                }
                DisplayItem::Rect {
                    border_width,
                    border_color,
                    ..
                } if !encoded => *border_width == ring.width && *border_color == ring.color,
                _ => false,
            }
    })
}

#[test]
fn tabbing_through_all_controls_emits_theme_ring_on_rect_and_quad() {
    let runtime = Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());
    let root_element = Container::new()
        .style(Style::new().axis(Axis::Column).gap(4.0))
        .child(
            Button::builder()
                .style(Style::new().width(px(120.0)).height(px(32.0)))
                .child(Text::builder().arg("Button").build())
                .build(),
        )
        .child(
            Checkbox::new("Accept")
                .style(Style::new().width(px(120.0)).height(px(32.0)))
                .build(),
        )
        .child(
            Slider::new(50)
                .range(0.0, 100.0, 5.0)
                .style(Style::new().width(px(120.0)).height(px(24.0)))
                .build(),
        )
        .child(
            Dropdown::new("Engine")
                .options(vec![SelectOption::new("a", "Alpha")])
                .selected(0)
                .style(Style::new().width(px(120.0)).height(px(32.0)))
                .build(),
        )
        .child(
            Tabs::new()
                .tabs(vec!["General".into(), "Advanced".into()])
                .style(Style::new().width(px(160.0)).height(px(32.0)))
                .build(),
        )
        .child(
            ResizeHandle::new(Axis::Row, 200.0, 100.0, 300.0)
                .style(Style::new().width(px(12.0)).height(px(32.0)))
                .build(),
        )
        .child(
            Text::builder()
                .arg("Editable")
                .editable(true)
                .style(Style::new().width(px(120.0)).height(px(32.0)))
                .build(),
        )
        .child(
            Container::new()
                .style(Style::new().width(px(120.0)).height(px(32.0)))
                .build()
                .focusable(true),
        )
        .build();

    let _mounted = view.set_content(&mut tree, vec![root_element]).unwrap();
    tree.drain_commands();
    let measurer = NaiveMeasurer;
    tree.compute_layout(Size::new(400.0, 600.0), &measurer)
        .unwrap();

    let mut visited = Vec::new();
    for _ in 0..8 {
        dispatch_tab(&mut tree);
        let focused = tree
            .focused()
            .expect("tabbing should focus each built-in and custom control");
        visited.push(focused);
        assert!(tree.is_focus_visible(focused));

        tree.set_encoded_paint(false);
        let rect_scene = tree.emit_scene();
        assert!(
            has_theme_ring(&rect_scene, focused, false),
            "expected Rect theme focus ring for focused control {:?}",
            focused
        );

        tree.set_encoded_paint(true);
        let quad_scene = tree.emit_scene();
        assert!(
            has_theme_ring(&quad_scene, focused, true),
            "expected Quad theme focus ring for focused control {:?}",
            focused
        );
    }

    visited.sort_by_key(|id| id.raw().index);
    visited.dedup();
    assert_eq!(
        visited.len(),
        8,
        "all 8 focusable controls should be visited via Tab"
    );
}

#[test]
fn pointer_move_preserves_focus_visible_and_theme_ring_while_enabling_hover() {
    let runtime = Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());
    let hover_bg = Oklch::new(0.4, 0.05, 220.0);
    let element = Button::builder()
        .style(Style::new().width(px(120.0)).height(px(32.0)))
        .child(Text::builder().arg("Action").build())
        .build()
        .hover_style(Style::new().background(hover_bg));

    let button = view.set_content(&mut tree, vec![element]).unwrap()[0];
    tree.drain_commands();
    let measurer = NaiveMeasurer;
    tree.compute_layout(Size::new(300.0, 200.0), &measurer)
        .unwrap();

    dispatch_tab(&mut tree);
    assert_eq!(tree.focused(), Some(button));
    assert!(tree.interaction_state(button).focus_visible());
    assert!(has_theme_ring(&tree.emit_scene(), button, false));

    route_input(&mut tree, &pointer_move(Point::new(20.0, 16.0)), |_, _| {
        true
    });
    tree.drain_commands();
    let state = tree.interaction_state(button);
    assert!(
        state.focus_visible(),
        "PointerMove must not clear focus_visible"
    );
    assert!(
        state.hover_visible(),
        "PointerMove must still enable hover_visible"
    );
    assert_eq!(tree.paint(button).unwrap().fill, Some(hover_bg));
    assert!(
        has_theme_ring(&tree.emit_scene(), button, false),
        "theme focus ring must remain emitted after PointerMove"
    );
}

#[test]
fn pointer_down_clears_keyboard_focus_visible_and_touches_paint() {
    let runtime = Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());
    let element = Button::builder()
        .style(Style::new().width(px(120.0)).height(px(32.0)))
        .child(Text::builder().arg("Click me").build())
        .build();

    let button = view.set_content(&mut tree, vec![element]).unwrap()[0];
    tree.drain_commands();
    let measurer = NaiveMeasurer;
    tree.compute_layout(Size::new(300.0, 200.0), &measurer)
        .unwrap();

    dispatch_tab(&mut tree);
    assert!(tree.interaction_state(button).focus_visible());
    assert!(has_theme_ring(&tree.emit_scene(), button, false));

    // Incidental pointer movement before clicking keeps focus_visible active.
    route_input(&mut tree, &pointer_move(Point::new(20.0, 16.0)), |_, _| {
        true
    });
    tree.drain_commands();
    assert!(tree.interaction_state(button).focus_visible());

    let version_before = tree.content_version();
    route_input(&mut tree, &pointer_down(Point::new(20.0, 16.0)), |_, _| {
        true
    });
    tree.drain_commands();

    assert!(
        tree.content_version() > version_before,
        "PointerDown clearing focus_visible must call touch_paint"
    );
    assert!(!tree.interaction_state(button).focus_visible());
    assert!(
        !has_theme_ring(&tree.emit_scene(), button, false),
        "theme focus ring must be hidden after PointerDown"
    );
}

#[test]
fn set_focused_invalidates_paint_in_auto_mode() {
    let mut tree = UiTree::new();
    let spec = NodeSpec::new(
        NodeKind::Box(BoxContent::default()),
        aqua_ui::style::LayoutStyle::default(),
    );
    let node = tree.mount_spec(spec);
    tree.get_mut(node).unwrap().focusable = true;
    assert_eq!(tree.paint(node).unwrap().focus_ring, FocusRing::Auto);

    let before_focus = tree.content_version();
    assert!(tree.set_focused(Some(node)));
    assert!(
        tree.content_version() > before_focus,
        "set_focused must touch_paint when focus_ring is FocusRing::Auto"
    );

    let before_blur = tree.content_version();
    assert!(tree.set_focused(None));
    assert!(
        tree.content_version() > before_blur,
        "blurring must touch_paint when focus_ring is FocusRing::Auto"
    );
}

#[test]
fn custom_focus_ring_and_clear_focus_ring_override_fallback() {
    let runtime = Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());
    let custom_color = Oklch::new(0.72, 0.14, 150.0);
    let alt_bg = Oklch::new(0.30, 0.08, 250.0);

    let root = Container::new()
        .style(Style::new().axis(Axis::Column))
        .child(
            Button::builder()
                .style(
                    Style::new()
                        .width(px(120.0))
                        .height(px(32.0))
                        .focus_ring(3.0, custom_color),
                )
                .child(Text::builder().arg("Custom").build())
                .build(),
        )
        .child(
            Button::builder()
                .style(
                    Style::new()
                        .width(px(120.0))
                        .height(px(32.0))
                        .clear_focus_ring(),
                )
                .child(Text::builder().arg("Suppressed").build())
                .build()
                .focus_visible_style(Style::new().background(alt_bg)),
        )
        .build();

    let _mounted = view.set_content(&mut tree, vec![root]).unwrap();
    tree.drain_commands();
    let measurer = NaiveMeasurer;
    tree.compute_layout(Size::new(300.0, 200.0), &measurer)
        .unwrap();

    // First Tab -> Custom focus ring button.
    dispatch_tab(&mut tree);
    let custom_btn = tree.focused().unwrap();
    let scene = tree.emit_scene();
    assert!(
        !has_theme_ring(&scene, custom_btn, false),
        "custom focus_ring should replace fallback"
    );
    assert!(scene.iter().any(|(node, item)| {
        *node == custom_btn
            && matches!(
                item,
                DisplayItem::Rect {
                    border_width,
                    border_color,
                    ..
                } if (*border_width - 3.0).abs() < f32::EPSILON && *border_color == custom_color
            )
    }));

    // Second Tab -> clear_focus_ring button with custom focus_visible_style.
    dispatch_tab(&mut tree);
    let suppressed_btn = tree.focused().unwrap();
    let scene = tree.emit_scene();
    assert!(
        !has_theme_ring(&scene, suppressed_btn, false),
        "clear_focus_ring should suppress fallback"
    );
    assert_eq!(tree.paint(suppressed_btn).unwrap().fill, Some(alt_bg));

    // Invalid custom focus ring width still fails check_paint.
    let mut bad_tree = UiTree::new();
    let mut bad_view = View::new(runtime.create_scope(), bad_tree.command_sink());
    let invalid = Button::builder()
        .style(Style::new().focus_ring(-1.0, custom_color))
        .build();
    assert_eq!(
        bad_view.set_content(&mut bad_tree, vec![invalid]),
        Err(MountError::Lower(LowerError::InvalidFocusRing))
    );
}

#[test]
fn focused_checkbox_tracks_theme_changes_without_covering_its_label() {
    use aqua_ui::theme::ControlTheme;
    let runtime = Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());
    let control = view
        .set_content(&mut tree, vec![Checkbox::new("Accept").build()])
        .unwrap()[0];
    tree.drain_commands();
    tree.compute_layout(Size::new(300.0, 200.0), &NaiveMeasurer)
        .unwrap();
    dispatch_tab(&mut tree);
    let indicator = tree.rect(tree.get(control).unwrap().children[0]).unwrap();
    for theme in [ControlTheme::Dark, ControlTheme::Light] {
        tree.set_control_theme(theme);
        let ring = theme.focus_ring();
        assert!(tree.emit_scene().iter().any(|(id, item)| *id == control && matches!(item, DisplayItem::Rect {bounds, border_color, ..} if *bounds == indicator.inflate(ring.width) && *border_color == ring.color)));
    }
}

#[test]
fn focus_resting_on_a_plain_container_paints_no_ring() {
    let runtime = Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());
    let control = || {
        Container::new()
            .style(Style::new().width(px(120.0)).height(px(32.0)))
            .build()
            .focusable(true)
    };
    let root = Container::new().child(control()).child(control()).build();
    let container = view.set_content(&mut tree, vec![root]).unwrap()[0];
    tree.drain_commands();
    tree.compute_layout(Size::new(300.0, 200.0), &NaiveMeasurer)
        .unwrap();
    let children = tree.get(container).unwrap().children.clone();
    let (blurred, removed) = (children[0], children[1]);

    dispatch_tab(&mut tree);
    assert_eq!(tree.focused(), Some(blurred));
    assert!(has_theme_ring(&tree.emit_scene(), blurred, false));
    tree.set_focusable(blurred, false);
    tree.drain_commands();
    assert_eq!(tree.focused(), Some(container));
    assert!(!has_theme_ring(&tree.emit_scene(), container, false));

    assert!(tree.set_focused(Some(removed)));
    tree.drain_commands();
    assert!(has_theme_ring(&tree.emit_scene(), removed, false));
    tree.remove(removed);
    tree.drain_commands();
    assert_eq!(tree.focused(), Some(container));
    assert!(!has_theme_ring(&tree.emit_scene(), container, false));
}

#[test]
fn custom_focus_ring_appears_only_for_keyboard_focus() {
    let runtime = Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());
    let custom_color = Oklch::new(0.72, 0.14, 150.0);
    let button = view
        .set_content(
            &mut tree,
            vec![Button::builder()
                .style(
                    Style::new()
                        .width(px(120.0))
                        .height(px(32.0))
                        .focus_ring(3.0, custom_color),
                )
                .child(Text::builder().arg("Custom").build())
                .build()],
        )
        .unwrap()[0];
    tree.drain_commands();
    tree.compute_layout(Size::new(300.0, 200.0), &NaiveMeasurer)
        .unwrap();
    let custom_ring = |tree: &mut UiTree| {
        tree.emit_scene().iter().any(|(node, item)| {
            *node == button
                && matches!(item, DisplayItem::Rect { border_color, .. } if *border_color == custom_color)
        })
    };

    aqua_ui::events::dispatch_input(&mut tree, &pointer_down(Point::new(20.0, 16.0)));
    assert_eq!(tree.focused(), Some(button));
    assert!(!custom_ring(&mut tree));

    tree.set_focused(None);
    dispatch_tab(&mut tree);
    assert_eq!(tree.focused(), Some(button));
    assert!(custom_ring(&mut tree));

    route_input(&mut tree, &pointer_down(Point::new(20.0, 16.0)), |_, _| {
        true
    });
    tree.drain_commands();
    assert!(!custom_ring(&mut tree));
}
