use std::cell::RefCell;
use std::rc::Rc;

use aqua_core::{
    InputEvent, Key, KeyEvent, Modifiers, NamedKey, NodeId, Point, PointerButton, PointerDetail,
    PointerEvent, PointerKind,
};
use aqua_runtime::{PopupOptions, Runtime};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::{
    controls::{Control, SelectOption, SliderRange},
    element::ui,
    overlay::CloseReason,
    style::{px, Axis, Style},
    tree::NodeKind,
};

fn key(key: NamedKey) -> InputEvent {
    InputEvent::KeyDown(KeyEvent {
        key: Key::Named(key),
        modifiers: Modifiers::NONE,
        repeat: false,
    })
}
fn pointer(at: Point, down: bool, contact: u64) -> InputEvent {
    let event = PointerEvent {
        contact,
        kind: PointerKind::Mouse,
        position: at,
        buttons: u8::from(down),
        detail: PointerDetail::NOT_REPORTED,
    };
    if down {
        InputEvent::PointerDown(event, PointerButton::Primary)
    } else {
        InputEvent::PointerUp(event, PointerButton::Primary)
    }
}
fn mounted(element: aqua_ui::element::Element) -> Runtime {
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime.mount(|_| element).unwrap();
    runtime.set_viewport(600.0, 400.0, 1.0);
    runtime.build_frame().unwrap();
    runtime
}
fn text_node(runtime: &Runtime, expected: &str) -> NodeId {
    runtime.tree().traverse().into_iter().find(|node| matches!(&runtime.tree().get(*node).unwrap().kind, NodeKind::Text(text) if text.text() == expected)).unwrap()
}

#[test]
fn slider_normalizes_ranges_tracks_captured_pointer_and_routes_keyboard_steps() {
    let range = SliderRange::new(f64::NAN, 10.0, 0.0);
    assert_eq!(range.snap(f64::INFINITY), 0.0);
    assert_eq!(SliderRange::new(10.0, 0.0, 3.0).snap(10.0), 10.0);
    let changes = Rc::new(RefCell::new(Vec::new()));
    let recorded = changes.clone();
    let mut runtime = mounted(
        ui::Slider::new(10)
            .range(10.0, 20.0, 1.0)
            .style(Style::new().width(px(200.0)).height(px(24.0)))
            .on_change(move |value| recorded.borrow_mut().push(value))
            .build(),
    );
    runtime.handle_input(&pointer(Point::new(50.0, 12.0), true, 7));
    runtime.handle_input(&InputEvent::PointerMove(PointerEvent {
        contact: 7,
        kind: PointerKind::Mouse,
        position: Point::new(500.0, 12.0),
        buttons: 1,
        detail: PointerDetail::NOT_REPORTED,
    }));
    runtime.handle_input(&pointer(Point::new(500.0, 12.0), false, 7));
    runtime.handle_input(&key(NamedKey::Home));
    runtime.handle_input(&key(NamedKey::Right));
    runtime.handle_input(&key(NamedKey::PageUp));
    assert_eq!(*changes.borrow(), vec![13.0, 20.0, 10.0, 11.0, 20.0]);
    let root = runtime.tree().root().unwrap();
    runtime.tree_mut().get_mut(root).unwrap().semantics.disabled = true;
    runtime.handle_input(&key(NamedKey::Left));
    assert_eq!(*changes.borrow(), vec![13.0, 20.0, 10.0, 11.0, 20.0]);
}

#[test]
fn select_skips_disabled_options_opens_bound_portal_and_restores_focus_after_commit() {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let recorded = changes.clone();
    let mut runtime = mounted(
        ui::Dropdown::new("Engine")
            .options(vec![
                SelectOption::new("a", "Alpha"),
                SelectOption::new("b", "Beta").disabled(true),
                SelectOption::new("g", "Gamma"),
            ])
            .selected(0)
            .on_select(move |index| recorded.borrow_mut().push(index))
            .style(Style::new().width(px(220.0)).height(px(32.0)))
            .build(),
    );
    let owner = runtime.tree().root().unwrap();
    runtime.tree_mut().set_focused(Some(owner));
    runtime.handle_input(&key(NamedKey::Down));
    assert_eq!(*changes.borrow(), vec![2]);
    runtime.handle_input(&key(NamedKey::Enter));
    runtime.build_frame().unwrap();
    assert!(runtime.tree().select_options(owner).unwrap().is_open());
    runtime.handle_input(&key(NamedKey::Home));
    runtime.handle_input(&key(NamedKey::Enter));
    assert_eq!(*changes.borrow(), vec![2, 0]);
    assert!(!runtime.tree().select_options(owner).unwrap().is_open());
    assert_eq!(runtime.tree().focused(), Some(owner));
    runtime.handle_input(&pointer(Point::new(20.0, 16.0), true, 0));
    runtime.handle_input(&pointer(Point::new(20.0, 16.0), false, 0));
    runtime.build_frame().unwrap();
    let gamma = runtime.tree().traverse().into_iter().rfind(|node| matches!(&runtime.tree().get(*node).unwrap().kind, NodeKind::Text(text) if text.text() == "Gamma")).unwrap();
    let bounds = runtime.tree().rect(gamma).unwrap();
    let at = Point::new(bounds.x + 3.0, bounds.y + 4.0);
    runtime.handle_input(&pointer(at, true, 0));
    runtime.handle_input(&pointer(at, false, 0));
    assert_eq!(*changes.borrow(), vec![2, 0, 2]);
    assert_eq!(runtime.tree().focused(), Some(owner));
}

#[test]
fn tabs_use_roving_keyboard_focus_and_emit_selection_before_tab_exits() {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let recorded = changes.clone();
    let mut runtime = mounted(
        ui::Container::new()
            .style(Style::new().axis(Axis::Column))
            .child(
                ui::Tabs::new()
                    .tabs(vec![
                        "General".into(),
                        "Appearance".into(),
                        "Advanced".into(),
                    ])
                    .on_select(move |index| recorded.borrow_mut().push(index))
                    .build(),
            )
            .child(
                ui::Button::builder()
                    .child(ui::Text::builder().arg("after").build())
                    .build(),
            )
            .build(),
    );
    let tabs = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| matches!(runtime.tree().control(*node), Some(Control::Tabs(_))))
        .unwrap();
    let children = runtime.tree().get(tabs).unwrap().children.clone();
    runtime.tree_mut().set_focused(Some(children[0]));
    runtime.handle_input(&key(NamedKey::Right));
    assert_eq!(runtime.tree().focused(), Some(children[1]));
    runtime.handle_input(&key(NamedKey::End));
    assert_eq!(runtime.tree().focused(), Some(children[2]));
    assert_eq!(*changes.borrow(), vec![1, 2]);
    runtime.handle_input(&key(NamedKey::Tab));
    assert_eq!(
        runtime.tree().focused(),
        runtime
            .tree()
            .get(text_node(&runtime, "after"))
            .unwrap()
            .parent
    );
}

#[test]
fn modal_bound_fields_survive_background_refresh_and_dispose_bindings_on_close() {
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    let (read, write) = runtime.scope().signal("draft".to_owned());
    runtime
        .mount(|_| {
            ui::Container::new()
                .style(Style::new().width(px(500.0)).height(px(350.0)))
                .child(
                    ui::Button::builder()
                        .child(ui::Text::builder().arg("open").build())
                        .build()
                        .with_key(1u64),
                )
                .build()
        })
        .unwrap();
    runtime.set_viewport(600.0, 400.0, 1.0);
    runtime.build_frame().unwrap();
    let owner = runtime
        .tree()
        .get(text_node(&runtime, "open"))
        .unwrap()
        .parent
        .unwrap();
    runtime.tree_mut().set_focused(Some(owner));
    let closed = Rc::new(RefCell::new(Vec::new()));
    let closed_events = closed.clone();
    let popup = runtime
        .open_popup(
            owner,
            ui::Container::new()
                .style(
                    Style::new()
                        .width(px(260.0))
                        .height(px(140.0))
                        .axis(Axis::Column),
                )
                .child(ui::Text::builder().arg(read).build())
                .child(
                    ui::Text::builder()
                        .bind((read, write))
                        .style(Style::new().width(px(220.0)).height(px(32.0)))
                        .build(),
                )
                .build(),
            PopupOptions::dialog().on_close(move |reason| closed_events.borrow_mut().push(reason)),
        )
        .unwrap();
    runtime.build_frame().unwrap();
    runtime.handle_input(&InputEvent::TextInput {
        text: "!".to_owned(),
    });
    runtime.build_frame().unwrap();
    assert_eq!(read.get(), "!draft");
    runtime
        .refresh(vec![ui::Container::new()
            .style(Style::new().width(px(500.0)).height(px(350.0)))
            .child(
                ui::Button::builder()
                    .child(ui::Text::builder().arg("open").build())
                    .build()
                    .with_key(1u64),
            )
            .build()])
        .unwrap();
    runtime.build_frame().unwrap();
    assert!(runtime.host().is_open(popup));
    runtime.handle_input(&key(NamedKey::Escape));
    assert_eq!(*closed.borrow(), vec![CloseReason::Escape]);
    assert_eq!(runtime.tree().focused(), Some(owner));
    let count = runtime.tree().traverse().len();
    write.set("after close".to_owned());
    runtime.build_frame().unwrap();
    assert_eq!(runtime.tree().traverse().len(), count);
    assert!(!runtime.close_popup(popup));
    assert_eq!(*closed.borrow(), vec![CloseReason::Escape]);
}

#[test]
fn keyed_aligned_reveal_finds_popup_and_rejects_ambiguous_keys() {
    use aqua_ui::collection::{CollectionRevealAlignment, List};
    use aqua_ui::element::Element;

    fn collection() -> Element {
        let mut descriptor = List::new()
            .items(0..100usize)
            .key(|index| *index)
            .row(|index| ui::Text::builder().arg(format!("line-{index}")).build())
            .style(Style::new().width(px(200.0)).height(px(120.0)))
            .estimated_row_height(px(24.0))
            .virtualize()
            .descriptor();
        descriptor.fixed_row_height = true;
        Element::collection(descriptor).with_key("resource-lines")
    }

    let mut runtime = mounted(
        ui::Container::new()
            .style(Style::new().width(px(500.0)).height(px(350.0)))
            .child(
                ui::Button::builder()
                    .child(ui::Text::builder().arg("open").build())
                    .build(),
            )
            .build(),
    );
    runtime.set_viewport(600.0, 400.0, 1.0);
    runtime.build_frame().unwrap();
    let owner = runtime
        .tree()
        .get(text_node(&runtime, "open"))
        .unwrap()
        .parent
        .unwrap();
    let first = runtime
        .open_popup(owner, collection(), PopupOptions::dialog())
        .unwrap();
    assert!(!runtime.reveal_collection_item_aligned(
        "resource-lines",
        10,
        CollectionRevealAlignment::Start
    ));
    assert!(runtime
        .collection_item_target_aligned("resource-lines", 10, CollectionRevealAlignment::Start)
        .is_none());
    runtime.build_frame().unwrap();
    let initial = runtime
        .tree()
        .scroll_offset(runtime.host().popup_root(first).unwrap())
        .unwrap();
    assert_eq!(
        runtime
            .collection_item_target_aligned("resource-lines", 10, CollectionRevealAlignment::Start)
            .unwrap()
            .y,
        240.0
    );
    assert_eq!(
        runtime
            .tree()
            .scroll_offset(runtime.host().popup_root(first).unwrap())
            .unwrap(),
        initial
    );
    assert!(runtime.reveal_collection_item_aligned(
        "resource-lines",
        10,
        CollectionRevealAlignment::Start
    ));
    let key = aqua_ui::tree::hash_key(aqua_ui::element::Key::from("resource-lines"));
    let first_node = runtime.host().popup_root(first).unwrap();
    assert_eq!(runtime.tree().get(first_node).unwrap().key, Some(key));
    assert_eq!(runtime.tree().scroll_offset(first_node).unwrap().y, 240.0);
    let second = runtime
        .open_popup(owner, collection(), PopupOptions::dialog())
        .unwrap();
    runtime.build_frame().unwrap();
    let before = runtime.tree().scroll_offset(first_node).unwrap();
    assert!(runtime
        .collection_item_target_aligned("resource-lines", 20, CollectionRevealAlignment::Start)
        .is_none());
    assert!(!runtime.reveal_collection_item_aligned(
        "resource-lines",
        20,
        CollectionRevealAlignment::Start
    ));
    assert_eq!(runtime.tree().scroll_offset(first_node).unwrap(), before);
    assert!(runtime.close_popup(second));
    assert!(runtime.reveal_collection_item_aligned(
        "resource-lines",
        20,
        CollectionRevealAlignment::Start
    ));
    assert_eq!(runtime.tree().scroll_offset(first_node).unwrap().y, 480.0);
    assert!(runtime.close_popup(first));
    assert!(!runtime.reveal_collection_item_aligned(
        "resource-lines",
        10,
        CollectionRevealAlignment::Start
    ));
}

#[test]
fn declarative_popup_and_pointer_context_menu_mount_interactive_bound_content() {
    let activated = Rc::new(RefCell::new(0));
    let choices = activated.clone();
    let mut runtime = mounted(
        ui::Container::new()
            .style(
                Style::new()
                    .axis(Axis::Column)
                    .width(px(400.0))
                    .height(px(200.0)),
            )
            .child(
                ui::Button::builder()
                    .style(Style::new().width(px(120.0)).height(px(32.0)))
                    .child(ui::Text::builder().arg("settings").build())
                    .build()
                    .popup(PopupOptions::dialog(), || {
                        ui::Container::new()
                            .style(Style::new().width(px(200.0)).height(px(80.0)))
                            .child(
                                ui::Text::builder()
                                    .arg("name")
                                    .editable(true)
                                    .style(Style::new().width(px(180.0)).height(px(32.0)))
                                    .build(),
                            )
                            .build()
                    }),
            )
            .child(
                ui::Button::builder()
                    .style(Style::new().width(px(120.0)).height(px(32.0)))
                    .child(ui::Text::builder().arg("item").build())
                    .build()
                    .context_menu(move || {
                        let choices = choices.clone();
                        ui::Container::new()
                            .style(Style::new().width(px(140.0)).height(px(40.0)))
                            .child(
                                ui::Button::builder()
                                    .style(Style::new().width(px(140.0)).height(px(32.0)))
                                    .child(ui::Text::builder().arg("inspect").build())
                                    .on_activate(move || *choices.borrow_mut() += 1)
                                    .build(),
                            )
                            .build()
                    }),
            )
            .build(),
    );
    runtime.handle_input(&pointer(Point::new(10.0, 12.0), true, 0));
    runtime.handle_input(&pointer(Point::new(10.0, 12.0), false, 0));
    runtime.build_frame().unwrap();
    runtime.handle_input(&InputEvent::TextInput {
        text: "new ".into(),
    });
    assert!(runtime.tree().traverse().iter().any(|node| matches!(&runtime.tree().get(*node).unwrap().kind, NodeKind::Text(text) if text.text() == "new name")));
    runtime.handle_input(&key(NamedKey::Escape));
    let at = Point::new(40.0, 45.0);
    runtime.handle_input(&InputEvent::PointerDown(
        PointerEvent {
            contact: 0,
            kind: PointerKind::Mouse,
            position: at,
            buttons: 2,
            detail: PointerDetail::NOT_REPORTED,
        },
        PointerButton::Secondary,
    ));
    runtime.build_frame().unwrap();
    let inspect = text_node(&runtime, "inspect");
    let rect = runtime.tree().rect(inspect).unwrap();
    assert!(rect.x >= at.x && rect.y >= at.y);
    runtime.handle_input(&key(NamedKey::Enter));
    assert_eq!(*activated.borrow(), 1);
}

#[test]
fn delayed_tooltip_uses_runtime_deadline_preserves_focus_and_cancels_on_leave() {
    use crate::support;
    use aqua_protocol::Instant;

    let mut runtime = mounted(
        ui::Button::builder()
            .style(Style::new().width(px(120.0)).height(px(32.0)))
            .child(ui::Text::builder().arg("usage").build())
            .build()
            .tooltip(0.5, || {
                ui::Container::new()
                    .style(Style::new().width(px(200.0)).height(px(40.0)))
                    .child(ui::Text::builder().arg("remaining quota").build())
                    .build()
            }),
    );
    let focus = runtime.tree().focused();
    runtime.advance_clock(1.0);
    runtime.handle_input(&InputEvent::PointerMove(PointerEvent {
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(5.0, 8.0),
        buttons: 0,
        detail: PointerDetail::NOT_REPORTED,
    }));
    let pending = support::frame(&mut runtime, 1.1);
    assert_eq!(pending.wake_at, Some(Instant::from_secs_f64(1.5)));
    assert!(runtime.host().render_plan().is_empty());
    support::frame(&mut runtime, 1.6);
    assert!(!runtime.host().render_plan().is_empty());
    assert_eq!(runtime.tree().focused(), focus);
    runtime.handle_input(&InputEvent::PointerMove(PointerEvent {
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(400.0, 200.0),
        buttons: 0,
        detail: PointerDetail::NOT_REPORTED,
    }));
    // Stays open during the 200ms grace window after pointer leave.
    assert!(!runtime.host().render_plan().is_empty());
    let closing = support::frame(&mut runtime, 1.7);
    assert_eq!(closing.wake_at, Some(Instant::from_secs_f64(1.8)));
    assert!(!runtime.host().render_plan().is_empty());
    assert_eq!(support::frame(&mut runtime, 2.0).wake_at, None);
    assert!(runtime.host().render_plan().is_empty());
}

#[test]
fn a_press_beside_an_open_tooltip_closes_it_and_still_reaches_its_target() {
    use crate::support;

    let presses = Rc::new(RefCell::new(0));
    let counted = presses.clone();
    let mut runtime = mounted(
        ui::Container::new()
            .style(Style::new().axis(Axis::Row))
            .child(
                ui::Container::new()
                    .style(Style::new().width(px(120.0)).height(px(32.0)))
                    .build()
                    .tooltip(0.5, || {
                        ui::Container::new()
                            .style(Style::new().width(px(200.0)).height(px(40.0)))
                            .build()
                    }),
            )
            .child(
                ui::Button::builder()
                    .style(Style::new().width(px(60.0)).height(px(32.0)))
                    .on_activate(move || *counted.borrow_mut() += 1)
                    .build(),
            )
            .build(),
    );
    let pointer = |x, buttons| PointerEvent {
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(x, 8.0),
        buttons,
        detail: PointerDetail::NOT_REPORTED,
    };
    runtime.advance_clock(1.0);
    runtime.handle_input(&InputEvent::PointerMove(pointer(5.0, 0)));
    support::frame(&mut runtime, 1.6);
    assert!(!runtime.host().render_plan().is_empty());
    runtime.handle_input(&InputEvent::PointerMove(pointer(130.0, 0)));
    runtime.handle_input(&InputEvent::PointerDown(
        pointer(130.0, 1),
        PointerButton::Primary,
    ));
    runtime.handle_input(&InputEvent::PointerUp(
        pointer(130.0, 0),
        PointerButton::Primary,
    ));
    assert_eq!(*presses.borrow(), 1);
    assert!(runtime.host().render_plan().is_empty());
}

#[test]
fn keyboard_focus_opens_tooltip_anchored_to_trigger_preserves_focus_callback_and_closes_on_blur() {
    use crate::support;
    use aqua_core::Role;

    let focus_events = Rc::new(RefCell::new(Vec::new()));
    let recorded = focus_events.clone();
    let mut runtime = mounted(
        ui::Container::new()
            .style(Style::new().axis(Axis::Column))
            .child(
                ui::Button::builder()
                    .style(Style::new().width(px(120.0)).height(px(32.0)))
                    .child(ui::Text::builder().arg("usage").build())
                    .build()
                    .on_focus_change(move |focused| recorded.borrow_mut().push(focused))
                    .pointer_tooltip(|| {
                        ui::Container::new()
                            .style(Style::new().width(px(200.0)).height(px(40.0)))
                            .child(ui::Text::builder().arg("remaining quota").build())
                            .build()
                    }),
            )
            .child(
                ui::Button::builder()
                    .style(Style::new().width(px(120.0)).height(px(32.0)))
                    .child(ui::Text::builder().arg("next").build())
                    .build(),
            )
            .build(),
    );

    let root = runtime.tree().root().unwrap();
    let children = runtime.tree().get(root).unwrap().children.clone();
    let trigger = children[0];
    let next_button = children[1];

    // Place pointer far away from the trigger to prove focus ignores pointer_anchored.
    runtime.advance_clock(1.0);
    runtime.handle_input(&InputEvent::PointerMove(PointerEvent {
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(400.0, 300.0),
        buttons: 0,
        detail: PointerDetail::NOT_REPORTED,
    }));

    // Focus trigger via Tab.
    runtime.handle_input(&key(NamedKey::Tab));
    assert_eq!(runtime.tree().focused(), Some(trigger));
    assert_eq!(*focus_events.borrow(), vec![true]);

    support::frame(&mut runtime, 1.6);
    assert_eq!(runtime.tree().focused(), Some(trigger));
    let plan = runtime.host().render_plan();
    assert_eq!(plan.len(), 1);
    let trigger_rect = runtime.tree().rect(trigger).unwrap();
    let tooltip_bounds = plan[0].bounds;
    // Anchored below the trigger (within 10px of trigger bottom), not near pointer (400, 300).
    assert!(
        (tooltip_bounds.y - (trigger_rect.bottom() + 4.0)).abs() < 2.0,
        "expected tooltip anchored below trigger rect {trigger_rect:?}, got {tooltip_bounds:?}"
    );
    assert!(tooltip_bounds.x < 250.0);

    // Semantic tree exposes tooltip text on Role::Tooltip and links trigger.described_by.
    let semantics = runtime.tree().emit_semantics();
    let tooltip_sem = semantics
        .iter()
        .find(|node| node.role == Role::Tooltip)
        .expect("tooltip semantic node should be present");
    assert_eq!(tooltip_sem.label, "remaining quota");
    let trigger_sem = semantics
        .iter()
        .find(|node| node.node == trigger)
        .expect("trigger semantic node should be present");
    assert_eq!(trigger_sem.described_by, vec![tooltip_sem.node]);

    for position in [Point::new(5.0, 8.0), Point::new(400.0, 300.0)] {
        runtime.handle_input(&InputEvent::PointerMove(PointerEvent {
            contact: 0,
            kind: PointerKind::Mouse,
            position,
            buttons: 0,
            detail: PointerDetail::NOT_REPORTED,
        }));
    }
    support::frame(&mut runtime, 1.95);
    assert_eq!(runtime.host().render_plan().len(), 1);

    runtime.handle_input(&key(NamedKey::Tab));
    assert_eq!(runtime.tree().focused(), Some(next_button));
    assert_eq!(*focus_events.borrow(), vec![true, false]);
    assert!(runtime.host().render_plan().is_empty());
    let semantics = runtime.tree().emit_semantics();
    let trigger_sem = semantics.iter().find(|node| node.node == trigger).unwrap();
    assert!(trigger_sem.described_by.is_empty());

    // Focusing via UiTree::set_focused also opens the tooltip, and window blur closes immediately.
    runtime.advance_clock(2.0);
    runtime.tree_mut().set_focused(Some(trigger));
    support::frame(&mut runtime, 2.05);
    support::frame(&mut runtime, 2.6);
    assert_eq!(runtime.host().render_plan().len(), 1);
    assert_eq!(runtime.tree().focused(), Some(trigger));
    runtime.handle_input(&InputEvent::Focused(false));
    assert!(runtime.host().render_plan().is_empty());
    let semantics = runtime.tree().emit_semantics();
    let trigger_sem = semantics.iter().find(|node| node.node == trigger).unwrap();
    assert!(trigger_sem.described_by.is_empty());
}

#[test]
fn pointer_crossing_gap_onto_tooltip_keeps_it_open_and_leaving_both_closes_after_grace() {
    use crate::support;
    use aqua_protocol::Instant;

    let mut runtime = mounted(
        ui::Button::builder()
            .style(Style::new().width(px(120.0)).height(px(32.0)))
            .child(ui::Text::builder().arg("usage").build())
            .build()
            .tooltip(0.5, || {
                ui::Container::new()
                    .style(Style::new().width(px(120.0)).height(px(40.0)))
                    .child(ui::Text::builder().arg("remaining quota").build())
                    .build()
            }),
    );

    runtime.advance_clock(1.0);
    runtime.handle_input(&InputEvent::PointerMove(PointerEvent {
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(20.0, 16.0),
        buttons: 0,
        detail: PointerDetail::NOT_REPORTED,
    }));
    support::frame(&mut runtime, 1.6);
    let plan = runtime.host().render_plan();
    assert_eq!(plan.len(), 1);
    let tooltip_bounds = plan[0].bounds;

    // Move into the 4px gap between trigger (y=0..32) and tooltip (y=36..76).
    runtime.advance_clock(1.65);
    runtime.handle_input(&InputEvent::PointerMove(PointerEvent {
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(20.0, 34.0),
        buttons: 0,
        detail: PointerDetail::NOT_REPORTED,
    }));
    let closing = support::frame(&mut runtime, 1.7);
    assert_eq!(closing.wake_at, Some(Instant::from_secs_f64(1.65 + 0.2)));
    assert_eq!(runtime.host().render_plan().len(), 1);

    // Enter tooltip portal before the 200ms grace deadline expires.
    runtime.advance_clock(1.75);
    runtime.handle_input(&InputEvent::PointerMove(PointerEvent {
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(tooltip_bounds.x + 10.0, tooltip_bounds.y + 10.0),
        buttons: 0,
        detail: PointerDetail::NOT_REPORTED,
    }));
    let open = support::frame(&mut runtime, 1.9);
    assert_eq!(open.wake_at, None);
    assert_eq!(runtime.host().render_plan().len(), 1);

    // Leave both surfaces -> grace period starts, closes after 200ms.
    runtime.advance_clock(2.0);
    runtime.handle_input(&InputEvent::PointerMove(PointerEvent {
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(400.0, 300.0),
        buttons: 0,
        detail: PointerDetail::NOT_REPORTED,
    }));
    let closing_again = support::frame(&mut runtime, 2.1);
    assert_eq!(closing_again.wake_at, Some(Instant::from_secs_f64(2.2)));
    assert_eq!(runtime.host().render_plan().len(), 1);

    let closed = support::frame(&mut runtime, 2.25);
    assert_eq!(closed.wake_at, None);
    assert!(runtime.host().render_plan().is_empty());
}

#[test]
fn escape_closes_only_tooltip_inside_modal_dialog_and_modifiers_keep_tooltip_open() {
    use crate::support;
    use aqua_runtime::PopupOptions;

    let mut runtime = mounted(
        ui::Container::new()
            .style(Style::new().width(px(400.0)).height(px(300.0)))
            .build(),
    );
    let root = runtime.tree().root().unwrap();
    let dialog = runtime
        .open_popup(
            root,
            ui::Container::new()
                .style(Style::new().width(px(240.0)).height(px(120.0)))
                .child(
                    ui::Button::builder()
                        .style(Style::new().width(px(120.0)).height(px(32.0)))
                        .child(ui::Text::builder().arg("confirm").build())
                        .build()
                        .tooltip(0.2, || {
                            ui::Container::new()
                                .style(Style::new().width(px(160.0)).height(px(32.0)))
                                .child(ui::Text::builder().arg("apply changes").build())
                                .build()
                        }),
                )
                .build(),
            PopupOptions::dialog(),
        )
        .unwrap();

    // Dialog auto-focuses the first focusable button inside it, arming its tooltip.
    let trigger = runtime.tree().focused().expect("dialog button focused");
    support::frame(&mut runtime, 0.05);
    support::frame(&mut runtime, 0.3);
    assert_eq!(runtime.host().render_plan().len(), 2);
    assert_eq!(runtime.tree().focused(), Some(trigger));

    // Pressing Shift, Control, Alt, or non-Escape keys does not dismiss the open tooltip.
    for modifiers in [Modifiers::SHIFT, Modifiers::CONTROL, Modifiers::ALT] {
        runtime.handle_input(&InputEvent::ModifiersChanged(modifiers));
        runtime.handle_input(&InputEvent::KeyDown(KeyEvent {
            key: Key::Named(NamedKey::Down),
            modifiers,
            repeat: false,
        }));
        assert_eq!(
            runtime.host().render_plan().len(),
            2,
            "modifier {modifiers:?} should not dismiss tooltip"
        );
    }

    // Pressing Escape closes only the tooltip, returns consumed = true, keeps dialog open & trigger focused.
    let consumed = runtime.handle_input(&key(NamedKey::Escape));
    assert!(consumed);
    let plan = runtime.host().render_plan();
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0].id, dialog);
    assert_eq!(runtime.tree().focused(), Some(trigger));
    let semantics = runtime.tree().emit_semantics();
    let trigger_sem = semantics.iter().find(|node| node.node == trigger).unwrap();
    assert!(trigger_sem.described_by.is_empty());

    // Hovering trigger arms tooltip; pressing Escape before delay cancels the Armed tooltip.
    let trigger_rect = runtime.tree().rect(trigger).unwrap();
    runtime.advance_clock(1.0);
    runtime.handle_input(&InputEvent::PointerMove(PointerEvent {
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(trigger_rect.x + 10.0, trigger_rect.y + 10.0),
        buttons: 0,
        detail: PointerDetail::NOT_REPORTED,
    }));
    let armed = support::frame(&mut runtime, 1.05);
    assert!(armed.wake_at.is_some());
    // Escape cancels the armed tooltip (and closes the modal since no tooltip overlay is open yet).
    runtime.handle_input(&key(NamedKey::Escape));
    let after = support::frame(&mut runtime, 1.3);
    assert_eq!(after.wake_at, None);
    assert!(runtime.host().render_plan().is_empty());
}

#[test]
fn delayed_tooltip_sizes_content_that_wraps_to_its_own_height() {
    use crate::support;

    let mut runtime = mounted(
        ui::Button::builder()
            .style(Style::new().width(px(120.0)).height(px(32.0)))
            .child(ui::Text::builder().arg("usage").build())
            .build()
            .tooltip(0.5, || {
                ui::Container::new()
                    .style(Style::new().width(px(200.0)))
                    .child(ui::Text::builder().arg("remaining quota").build())
                    .build()
            }),
    );
    runtime.advance_clock(1.0);
    runtime.handle_input(&InputEvent::PointerMove(PointerEvent {
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(5.0, 8.0),
        buttons: 0,
        detail: PointerDetail::NOT_REPORTED,
    }));
    support::frame(&mut runtime, 1.1);
    support::frame(&mut runtime, 1.6);
    text_node(&runtime, "remaining quota");
}

#[test]
fn captured_resize_drag_clamps_and_continues_across_refresh_without_accumulating_deltas() {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let recorded = changes.clone();
    let mut runtime = mounted(
        ui::ResizeHandle::new(Axis::Row, 240.0, 180.0, 400.0)
            .style(Style::new().width(px(8.0)).height(px(200.0)))
            .on_resize(move |value| recorded.borrow_mut().push(value))
            .build(),
    );
    runtime.handle_input(&pointer(Point::new(4.0, 20.0), true, 3));
    runtime.handle_input(&InputEvent::PointerMove(PointerEvent {
        contact: 3,
        kind: PointerKind::Mouse,
        position: Point::new(84.0, 20.0),
        buttons: 1,
        detail: PointerDetail::NOT_REPORTED,
    }));
    let recorded = changes.clone();
    runtime
        .refresh(vec![ui::ResizeHandle::new(Axis::Row, 320.0, 180.0, 400.0)
            .style(Style::new().width(px(8.0)).height(px(200.0)))
            .on_resize(move |value| recorded.borrow_mut().push(value))
            .build()])
        .unwrap();
    runtime.handle_input(&InputEvent::PointerMove(PointerEvent {
        contact: 3,
        kind: PointerKind::Mouse,
        position: Point::new(104.0, 20.0),
        buttons: 1,
        detail: PointerDetail::NOT_REPORTED,
    }));
    runtime.handle_input(&InputEvent::PointerMove(PointerEvent {
        contact: 3,
        kind: PointerKind::Mouse,
        position: Point::new(404.0, 20.0),
        buttons: 1,
        detail: PointerDetail::NOT_REPORTED,
    }));
    runtime.handle_input(&pointer(Point::new(404.0, 20.0), false, 3));
    assert_eq!(*changes.borrow(), vec![320.0, 340.0, 400.0]);
}

#[test]
fn accessibility_controls_apply_range_actions_and_select_expansion_through_same_state_machine() {
    use crate::support;
    use aqua_protocol::{A11yAction, A11yActionData, A11yActionRequest};
    let changes = Rc::new(RefCell::new(Vec::new()));
    let output = changes.clone();
    let mut runtime = mounted(
        ui::Container::new()
            .style(Style::new().axis(Axis::Column))
            .child(
                ui::Slider::new(10)
                    .range(0.0, 20.0, 2.0)
                    .on_change(move |value| output.borrow_mut().push(value))
                    .build(),
            )
            .child(
                ui::Dropdown::new("Engine")
                    .options(vec![
                        SelectOption::new("a", "Alpha"),
                        SelectOption::new("b", "Beta"),
                    ])
                    .selected(0)
                    .build(),
            )
            .build(),
    );
    let slider = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| matches!(runtime.tree().control(*node), Some(Control::Slider(_))))
        .unwrap();
    for (action, data) in [
        (A11yAction::Increment, A11yActionData::None),
        (A11yAction::Decrement, A11yActionData::None),
        (A11yAction::SetValue, A11yActionData::Numeric(19.5)),
        (A11yAction::SetValue, A11yActionData::Numeric(f64::NAN)),
    ] {
        support::access(
            &mut runtime,
            A11yActionRequest {
                node: slider,
                action,
                data,
            },
        );
    }
    assert_eq!(*changes.borrow(), vec![12.0, 10.0, 20.0]);
    let numeric = runtime
        .tree()
        .emit_semantics()
        .into_iter()
        .find(|semantic| semantic.node == slider)
        .unwrap()
        .numeric_range
        .unwrap();
    assert_eq!(
        (numeric.min, numeric.max, numeric.value, numeric.step),
        (0.0, 20.0, 20.0, 2.0)
    );
    let select = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| matches!(runtime.tree().control(*node), Some(Control::Select(_))))
        .unwrap();
    support::access(
        &mut runtime,
        A11yActionRequest {
            node: select,
            action: A11yAction::Expand,
            data: A11yActionData::None,
        },
    );
    runtime.build_frame().unwrap();
    assert!(runtime.tree().select_options(select).unwrap().is_open());
    assert_eq!(
        runtime
            .tree()
            .emit_semantics()
            .into_iter()
            .find(|semantic| semantic.node == select)
            .unwrap()
            .expanded,
        Some(true)
    );
    support::access(
        &mut runtime,
        A11yActionRequest {
            node: select,
            action: A11yAction::Collapse,
            data: A11yActionData::None,
        },
    );
    assert!(!runtime.tree().select_options(select).unwrap().is_open());
    assert!(runtime.host().render_plan().is_empty());
}

#[test]
fn popup_structural_results_update_without_losing_caret_and_stop_observing_when_closed() {
    use std::cell::Cell;
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    let (query, write) = runtime.scope().signal(String::new());
    let after_close_write = write;
    let builds = Rc::new(Cell::new(0));
    let observed = builds.clone();
    runtime
        .mount(|_| {
            ui::Button::builder()
                .style(Style::new().width(px(120.0)).height(px(32.0)))
                .child(ui::Text::builder().arg("palette").build())
                .build()
                .popup_reactive(PopupOptions::dialog(), (query,), move |(filter,)| {
                    observed.set(observed.get() + 1);
                    ui::Container::new()
                        .style(
                            Style::new()
                                .axis(Axis::Column)
                                .width(px(260.0))
                                .height(px(100.0)),
                        )
                        .child(
                            ui::Text::builder()
                                .bind((query, write))
                                .style(Style::new().width(px(240.0)).height(px(30.0)))
                                .build()
                                .with_key("query"),
                        )
                        .children(
                            ["settings", "sources"]
                                .into_iter()
                                .filter(|value| value.contains(&filter))
                                .map(|value| {
                                    ui::Button::builder()
                                        .child(ui::Text::builder().arg(value).build())
                                        .build()
                                        .with_key(value)
                                }),
                        )
                        .build()
                })
        })
        .unwrap();
    runtime.set_viewport(600.0, 400.0, 1.0);
    runtime.build_frame().unwrap();
    runtime.handle_input(&pointer(Point::new(10.0, 10.0), true, 0));
    runtime.handle_input(&pointer(Point::new(10.0, 10.0), false, 0));
    runtime.build_frame().unwrap();
    let focused = runtime.tree().focused();
    runtime.handle_input(&InputEvent::TextInput { text: "s".into() });
    runtime.build_frame().unwrap();
    runtime.handle_input(&InputEvent::TextInput { text: "e".into() });
    runtime.build_frame().unwrap();
    assert_eq!(runtime.tree().focused(), focused);
    assert!(runtime.tree().traverse().iter().any(|node| matches!(&runtime.tree().get(*node).unwrap().kind, NodeKind::Text(text) if text.text() == "se")));
    assert!(!runtime.tree().traverse().iter().any(|node| matches!(&runtime.tree().get(*node).unwrap().kind, NodeKind::Text(text) if text.text() == "sources")));
    runtime.handle_input(&key(NamedKey::Escape));
    let after_close = builds.get();
    after_close_write.set("sources".into());
    runtime.build_frame().unwrap();
    assert_eq!(builds.get(), after_close);
}

#[test]
fn declarative_action_removed_by_refresh_does_not_leave_a_live_stale_callback() {
    use std::cell::Cell;
    let calls = Rc::new(Cell::new(0));
    let output = calls.clone();
    let mut runtime = mounted(
        ui::Button::builder()
            .style(Style::new().width(px(120.0)).height(px(32.0)))
            .on_activate(move || output.set(output.get() + 1))
            .build(),
    );
    runtime.handle_input(&pointer(Point::new(10.0, 10.0), true, 0));
    runtime.handle_input(&pointer(Point::new(10.0, 10.0), false, 0));
    assert_eq!(calls.get(), 1);
    runtime
        .refresh(vec![ui::Button::builder()
            .style(Style::new().width(px(120.0)).height(px(32.0)))
            .build()])
        .unwrap();
    runtime.handle_input(&pointer(Point::new(10.0, 10.0), true, 0));
    runtime.handle_input(&pointer(Point::new(10.0, 10.0), false, 0));
    assert_eq!(calls.get(), 1);
}

#[test]
fn keyboard_focus_ring_tracks_roving_focus_and_rejects_focus_inside_disabled_ancestors() {
    use aqua_core::{DisplayItem, Oklch};
    let color = Oklch::new(0.75, 0.12, 190.0);
    let mut runtime = mounted(
        ui::Container::new()
            .style(Style::new().axis(Axis::Column))
            .children(["first", "second"].into_iter().map(|name| {
                ui::Button::builder()
                    .style(
                        Style::new()
                            .width(px(100.0))
                            .height(px(32.0))
                            .focus_ring(2.0, color),
                    )
                    .child(ui::Text::builder().arg(name).build())
                    .build()
            }))
            .build(),
    );
    key_focus(&mut runtime, NamedKey::Tab);
    let first = runtime
        .tree()
        .get(text_node(&runtime, "first"))
        .unwrap()
        .parent
        .unwrap();
    assert_eq!(runtime.tree().focused(), Some(first));
    assert!(runtime.tree_mut().emit_scene().iter().any(|(node, item)| *node == first && matches!(item, DisplayItem::Rect { border_width: 2.0, border_color, .. } if *border_color == color)));
    key_focus(&mut runtime, NamedKey::Tab);
    assert!(!runtime
        .tree_mut()
        .emit_scene()
        .iter()
        .any(|(node, item)| *node == first
            && matches!(
                item,
                DisplayItem::Rect {
                    border_width: 2.0,
                    ..
                }
            )));
    let root = runtime.tree().root().unwrap();
    runtime.tree_mut().get_mut(root).unwrap().semantics.disabled = true;
    assert!(!runtime.tree_mut().set_focused(Some(first)));
}

fn key_focus(runtime: &mut Runtime, named: NamedKey) {
    runtime.handle_input(&key(named));
    runtime.build_frame().unwrap();
}

#[test]
fn static_multiline_authoring_measures_wrapped_paragraphs_and_survives_refresh() {
    let body = "First paragraph has enough words to wrap in the available width.\n\nThe second paragraph is visible too.";
    let content = |multiline| {
        ui::Text::builder()
            .arg(body)
            .multiline(multiline)
            .style(Style::new().width(px(160.0)))
            .build()
    };
    let mut runtime = mounted(content(true));
    let root = runtime.tree().root().unwrap();
    let wrapped_height = runtime.tree().rect(root).unwrap().h;
    assert!(wrapped_height > 60.0);
    runtime.refresh(vec![content(true)]).unwrap();
    runtime.build_frame().unwrap();
    assert_eq!(runtime.tree().rect(root).unwrap().h, wrapped_height);
    runtime.refresh(vec![content(false)]).unwrap();
    runtime.build_frame().unwrap();
    assert!(runtime.tree().rect(root).unwrap().h < wrapped_height / 2.0);
}

#[test]
fn select_typeahead_matches_unicode_case_and_cycles_repeated_characters() {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let output = changes.clone();
    let mut runtime = mounted(
        ui::Dropdown::new("City")
            .options(vec![
                SelectOption::new("a", "Ångström"),
                SelectOption::new("b", "Ålesund"),
                SelectOption::new("c", "Örn"),
            ])
            .selected(2)
            .on_select(move |index| output.borrow_mut().push(index))
            .build(),
    );
    let owner = runtime.tree().root().unwrap();
    runtime.tree_mut().set_focused(Some(owner));
    for character in ['Å', 'Å', 'Å'] {
        runtime.handle_input(&InputEvent::KeyDown(KeyEvent {
            key: Key::Char(character),
            modifiers: Modifiers::SHIFT,
            repeat: false,
        }));
    }
    assert_eq!(*changes.borrow(), vec![0, 1, 0]);
}

fn relative_luminance(color: aqua_core::Oklch) -> f32 {
    let [r, g, b, _] = color.to_srgb8();
    let [rl, gl, bl] = aqua_core::color::srgb8_to_linear([r, g, b]);
    0.2126 * rl + 0.7152 * gl + 0.0722 * bl
}

fn contrast_ratio(a: aqua_core::Oklch, b: aqua_core::Oklch) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (lighter, darker) = if la >= lb { (la, lb) } else { (lb, la) };
    (lighter + 0.05) / (darker + 0.05)
}

fn open_select_popup(runtime: &mut Runtime, owner: NodeId) -> NodeId {
    runtime.tree_mut().set_focused(Some(owner));
    runtime.handle_input(&key(NamedKey::Enter));
    runtime.build_frame().unwrap();
    assert!(runtime.tree().select_options(owner).unwrap().is_open());
    runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| runtime.tree().get(*node).unwrap().semantics.role == aqua_core::Role::ListBox)
        .expect("opened select menu popup")
}

#[test]
fn switching_themes_preserves_authored_colors_and_font_families() {
    use aqua_text::{FontFamily, TextStyle};
    use aqua_ui::theme::ControlTheme;
    let accent = aqua_core::Oklch::new(0.72, 0.1, 230.0);
    let family = FontFamily::Named("App Font".into());
    let style = TextStyle {
        families: vec![family.clone()],
        ..Default::default()
    };
    let mut runtime = mounted(
        ui::Container::column()
            .style(Style::new().text_style(style))
            .child(ui::Button::new("Default").build())
            .child(
                ui::Button::new("Custom")
                    .style(
                        Style::new()
                            .background(aqua_core::Oklch::BLACK)
                            .border_of(1.0, accent)
                            .focus_ring(1.5, accent)
                            .text_color(aqua_core::Oklch::WHITE),
                    )
                    .build(),
            )
            .build(),
    );
    let default = text_node(&runtime, "Default");
    let custom = text_node(&runtime, "Custom");
    for theme in [ControlTheme::Dark, ControlTheme::Light, ControlTheme::Dark] {
        runtime.tree_mut().set_control_theme(theme);
        runtime.build_frame().unwrap();
        for (node, fill, ink) in [
            (default, theme.primary(), theme.on_primary()),
            (custom, aqua_core::Oklch::BLACK, aqua_core::Oklch::WHITE),
        ] {
            let record = runtime.tree().get(node).unwrap();
            let NodeKind::Text(label) = &record.kind else {
                panic!("missing button label")
            };
            assert_eq!(label.text_style.families, [family.clone()]);
            assert_eq!(label.color, ink);
            let paint = runtime.tree().get(record.parent.unwrap()).unwrap().paint();
            assert_eq!(paint.fill, Some(fill));
            if node == custom {
                assert_eq!(paint.border.unwrap().color, accent);
                assert_eq!(
                    paint.focus_ring,
                    aqua_ui::style::FocusRing::Custom(aqua_ui::style::Border {
                        width: 1.5,
                        color: accent
                    })
                );
            }
        }
    }
}

#[test]
fn default_dropdown_and_select_popup_meet_wcag_contrast() {
    let mut runtime = mounted(
        ui::Dropdown::new("Engine")
            .options(vec![
                SelectOption::new("a", "Alpha"),
                SelectOption::new("b", "Beta"),
            ])
            .selected(0)
            .build(),
    );
    let owner = runtime.tree().root().unwrap();
    let trigger_fill = runtime
        .tree()
        .get(owner)
        .unwrap()
        .paint()
        .fill
        .expect("default dropdown fill");
    let trigger_text_node = runtime.tree().get(owner).unwrap().children[0];
    let NodeKind::Text(trigger_text) = &runtime.tree().get(trigger_text_node).unwrap().kind else {
        panic!("expected dropdown label text");
    };
    let surface = runtime.tree().control_theme().background();
    let effective = surface.lerp(trigger_fill, trigger_fill.alpha);
    assert!(contrast_ratio(trigger_text.color, effective) >= 4.5);

    let menu = open_select_popup(&mut runtime, owner);
    let menu_bg = runtime
        .tree()
        .get(menu)
        .unwrap()
        .paint()
        .fill
        .expect("menu background");
    let item = runtime.tree().get(menu).unwrap().children[0];
    assert_eq!(runtime.tree().focused(), Some(item));
    assert_eq!(
        runtime.tree().get(item).unwrap().paint().fill,
        Some(runtime.tree().control_theme().muted())
    );
    let item_label_node = runtime.tree().get(item).unwrap().children[0];
    let NodeKind::Text(item_label) = &runtime.tree().get(item_label_node).unwrap().kind else {
        panic!("expected menu item label text");
    };
    assert!(contrast_ratio(item_label.color, menu_bg) >= 4.5);
    let theme = aqua_ui::theme::ControlTheme::Light;
    runtime.tree_mut().set_control_theme(theme);
    runtime.build_frame().unwrap();
    assert_eq!(
        runtime.tree().get(menu).unwrap().paint().fill,
        Some(theme.popover())
    );
    let NodeKind::Text(label) = &runtime.tree().get(item_label_node).unwrap().kind else {
        panic!("expected the open menu label to survive the switch");
    };
    assert!(contrast_ratio(label.color, theme.popover()) >= 4.5);
}

#[test]
fn select_popup_contrast_fallback_and_edge_cases() {
    // 1. Light trigger background without text color override falls back to black text + focus ring.
    let mut light_runtime = mounted(
        ui::Dropdown::new("Engine")
            .options(vec![SelectOption::new("a", "Alpha")])
            .selected(0)
            .style(Style::new().background(aqua_core::Oklch::WHITE))
            .build(),
    );
    let owner = light_runtime.tree().root().unwrap();
    let menu = open_select_popup(&mut light_runtime, owner);
    let menu_bg = light_runtime
        .tree()
        .get(menu)
        .unwrap()
        .paint()
        .fill
        .unwrap();
    assert_eq!(menu_bg, aqua_core::Oklch::WHITE);
    let item = light_runtime.tree().get(menu).unwrap().children[0];
    let aqua_ui::style::FocusRing::Custom(focus_ring) =
        light_runtime.tree().get(item).unwrap().paint().focus_ring
    else {
        panic!("missing menu focus ring")
    };
    let NodeKind::Text(item_label) = &light_runtime
        .tree()
        .get(light_runtime.tree().get(item).unwrap().children[0])
        .unwrap()
        .kind
    else {
        panic!("expected menu item label text");
    };
    assert_eq!(item_label.color, aqua_core::Oklch::BLACK);
    assert_eq!(focus_ring.color, aqua_core::Oklch::BLACK);
    assert!(contrast_ratio(item_label.color, menu_bg) >= 4.5);
    assert!(contrast_ratio(focus_ring.color, menu_bg) >= 3.0);

    // 2. Semi-transparent trigger background falls back to the opaque dark surface.
    let mut translucent_runtime = mounted(
        ui::Dropdown::new("Engine")
            .options(vec![SelectOption::new("a", "Alpha")])
            .selected(0)
            .style(Style::new().background(aqua_core::Oklch::WHITE.with_alpha(0.5)))
            .build(),
    );
    let owner = translucent_runtime.tree().root().unwrap();
    let menu = open_select_popup(&mut translucent_runtime, owner);
    let menu_bg = translucent_runtime
        .tree()
        .get(menu)
        .unwrap()
        .paint()
        .fill
        .unwrap();
    assert_eq!(
        menu_bg,
        translucent_runtime.tree().control_theme().popover()
    );
    assert_eq!(menu_bg.alpha, 1.0);
    let item = translucent_runtime.tree().get(menu).unwrap().children[0];
    let NodeKind::Text(item_label) = &translucent_runtime
        .tree()
        .get(translucent_runtime.tree().get(item).unwrap().children[0])
        .unwrap()
        .kind
    else {
        panic!("expected menu item label text");
    };
    assert!(contrast_ratio(item_label.color, menu_bg) >= 4.5);

    // 3. Accessible custom text color (>= 4.5:1) is preserved untouched.
    let custom_text = aqua_core::Oklch::new(0.92, 0.12, 95.0);
    let mut custom_runtime = mounted(
        ui::Dropdown::new("Engine")
            .options(vec![SelectOption::new("a", "Alpha")])
            .selected(0)
            .style(Style::new().text_color(custom_text))
            .build(),
    );
    let owner = custom_runtime.tree().root().unwrap();
    let menu = open_select_popup(&mut custom_runtime, owner);
    let menu_bg = custom_runtime
        .tree()
        .get(menu)
        .unwrap()
        .paint()
        .fill
        .unwrap();
    let item = custom_runtime.tree().get(menu).unwrap().children[0];
    let aqua_ui::style::FocusRing::Custom(focus_ring) =
        custom_runtime.tree().get(item).unwrap().paint().focus_ring
    else {
        panic!("missing menu focus ring")
    };
    let NodeKind::Text(item_label) = &custom_runtime
        .tree()
        .get(custom_runtime.tree().get(item).unwrap().children[0])
        .unwrap()
        .kind
    else {
        panic!("expected menu item label text");
    };
    assert_eq!(item_label.color, custom_text);
    assert_eq!(focus_ring.color, custom_text);
    assert!(contrast_ratio(item_label.color, menu_bg) >= 4.5);
}

#[test]
fn default_checkbox_and_slider_meet_non_text_contrast_and_keep_accessible_names() {
    let mut runtime = mounted(
        ui::Container::column()
            .child(ui::Checkbox::new("Agree").checked(true).build())
            .child(ui::Slider::new(0.5).build())
            .build(),
    );
    let snapshot = runtime.tree().emit_semantics();
    let checkbox_sem = snapshot
        .iter()
        .find(|node| node.role == aqua_core::Role::Checkbox)
        .expect("checkbox semantic node");
    assert_eq!(checkbox_sem.label, "Agree");
    let slider_sem = snapshot
        .iter()
        .find(|node| node.role == aqua_core::Role::Slider)
        .expect("slider semantic node");

    use aqua_ui::theme::ControlTheme;
    for theme in [ControlTheme::Dark, ControlTheme::Light, ControlTheme::Dark] {
        runtime.tree_mut().set_control_theme(theme);
        let checkbox_indicator = runtime.tree().get(checkbox_sem.node).unwrap().children[0];
        let checked_fill = runtime
            .tree()
            .get(checkbox_indicator)
            .unwrap()
            .paint()
            .fill
            .expect("checked checkbox indicator fill");
        assert!(contrast_ratio(checked_fill, theme.background()) >= 3.0);
        let checkmark_node = runtime.tree().get(checkbox_indicator).unwrap().children[0];
        let scene = runtime.tree_mut().emit_scene();
        let checkmark_color = scene
            .iter()
            .find_map(|(node, item)| {
                if *node != checkmark_node {
                    return None;
                }
                match item {
                    aqua_core::DisplayItem::Vector {
                        source: aqua_core::vector::VectorSource::Drawing(drawing),
                        ..
                    } => match drawing.paths.first()?.stroke.as_ref()?.brush {
                        aqua_core::vector::Brush::Solid(color) => Some(color),
                        _ => None,
                    },
                    _ => None,
                }
            })
            .expect("checked checkbox emits checkmark vector");
        assert_eq!(checkmark_color, theme.on_primary());
        assert!(contrast_ratio(checkmark_color, checked_fill) >= 3.0);

        let track = runtime.tree().get(slider_sem.node).unwrap().children[0];
        let slider_track_paint = runtime.tree().get(track).unwrap().paint().clone();
        let track_fill = slider_track_paint.fill.expect("slider track fill");
        let bar_node = runtime.tree().get(track).unwrap().children[0];
        let bar_fill = runtime
            .tree()
            .get(bar_node)
            .unwrap()
            .paint()
            .fill
            .expect("slider active bar fill");
        assert!(contrast_ratio(bar_fill, track_fill) >= 3.0);
    }
}

#[test]
fn default_controls_meet_minimum_24px_target_size() {
    use aqua_ui::style::Align;

    let runtime = mounted(
        ui::Container::new()
            .style(
                Style::new()
                    .axis(Axis::Column)
                    .align(Align::Start.into())
                    .gap(4.0),
            )
            .child(ui::Button::new("x").build())
            .child(ui::Checkbox::new("a").build())
            .child(ui::Dropdown::new("d").build())
            .child(
                ui::Tabs::new()
                    .tabs(vec!["1".to_owned(), "2".to_owned()])
                    .build(),
            )
            .child(
                ui::Container::new()
                    .style(Style::new().width(px(120.0)).height(px(120.0)))
                    .child(ui::ResizeHandle::new(Axis::Row, 60.0, 20.0, 100.0).build())
                    .build(),
            )
            .child(
                ui::Container::new()
                    .style(Style::new().width(px(120.0)).height(px(120.0)))
                    .child(ui::ResizeHandle::new(Axis::Column, 60.0, 20.0, 100.0).build())
                    .build(),
            )
            .build(),
    );

    let root = runtime.tree().root().unwrap();
    let children = runtime.tree().get(root).unwrap().children.clone();
    let button = children[0];
    let checkbox = children[1];
    let dropdown = children[2];
    let tabs = children[3];
    let row_resize = runtime.tree().get(children[4]).unwrap().children[0];
    let col_resize = runtime.tree().get(children[5]).unwrap().children[0];

    for (name, node) in [
        ("button", button),
        ("checkbox", checkbox),
        ("dropdown", dropdown),
        ("row_resize", row_resize),
        ("col_resize", col_resize),
    ] {
        let rect = runtime.tree().rect(node).unwrap();
        assert!(
            rect.w >= 24.0 && rect.h >= 24.0,
            "{name} expected >= 24x24, got {}x{}",
            rect.w,
            rect.h
        );
    }

    let checkbox_rect = runtime.tree().rect(checkbox).unwrap();
    let indicator = runtime.tree().get(checkbox).unwrap().children[0];
    let indicator_rect = runtime.tree().rect(indicator).unwrap();
    assert_eq!(indicator_rect.w, 16.0);
    assert_eq!(indicator_rect.h, 16.0);
    let expected_offset = (checkbox_rect.h - indicator_rect.h) / 2.0;
    assert!(
        ((indicator_rect.y - checkbox_rect.y) - expected_offset).abs() < 0.5,
        "checkbox indicator should be vertically centered inside 24px target"
    );

    let tab_nodes = runtime.tree().get(tabs).unwrap().children.clone();
    assert_eq!(tab_nodes.len(), 2);
    for (index, tab) in tab_nodes.into_iter().enumerate() {
        let rect = runtime.tree().rect(tab).unwrap();
        assert!(
            rect.w >= 24.0 && rect.h >= 24.0,
            "tab {index} expected >= 24x24, got {}x{}",
            rect.w,
            rect.h
        );
    }
}

#[test]
fn resize_handle_single_click_opens_step_popup_steps_without_closing_and_respects_boundaries() {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let recorded = changes.clone();
    let mut runtime = mounted(
        ui::ResizeHandle::new(Axis::Row, 200.0, 190.0, 215.0)
            .on_resize(move |value| recorded.borrow_mut().push(value))
            .build(),
    );

    let handle = runtime.tree().root().unwrap();
    let handle_rect = runtime.tree().rect(handle).unwrap();
    assert!(handle_rect.w >= 24.0 && handle_rect.h >= 24.0);
    let click_at = Point::new(handle_rect.x + 12.0, handle_rect.y + 12.0);
    runtime.handle_input(&pointer(click_at, true, 1));
    let release = Point::new(click_at.x + 2.0, click_at.y);
    runtime.handle_input(&pointer(release, false, 1));
    assert!(changes.borrow().is_empty());
    runtime.build_frame().unwrap();
    assert!(!runtime.host().render_plan().is_empty());

    let find_labeled = |runtime: &Runtime, label: &str| {
        runtime
            .tree()
            .traverse()
            .into_iter()
            .find(|node| runtime.tree().get(*node).unwrap().semantics.label == label)
            .unwrap()
    };
    let decrease = find_labeled(&runtime, "Decrease width");
    let increase = find_labeled(&runtime, "Increase width");
    for (name, node) in [("decrease", decrease), ("increase", increase)] {
        let rect = runtime.tree().rect(node).unwrap();
        assert!(
            rect.w >= 24.0 && rect.h >= 24.0,
            "{name} button expected >= 24x24, got {}x{}",
            rect.w,
            rect.h
        );
    }

    let click_node = |runtime: &mut Runtime, node: NodeId| {
        let rect = runtime.tree().rect(node).unwrap();
        let at = Point::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        runtime.handle_input(&pointer(at, true, 2));
        runtime.handle_input(&pointer(at, false, 2));
        runtime.build_frame().unwrap();
    };

    // Repeated taps step without closing the popup and clamp at max.
    click_node(&mut runtime, increase);
    assert!(!runtime.host().render_plan().is_empty());
    click_node(&mut runtime, increase);
    assert!(!runtime.host().render_plan().is_empty());
    click_node(&mut runtime, increase);
    assert_eq!(*changes.borrow(), vec![210.0, 215.0]);

    // Step back down and clamp at min.
    click_node(&mut runtime, decrease);
    click_node(&mut runtime, decrease);
    click_node(&mut runtime, decrease);
    click_node(&mut runtime, decrease);
    assert_eq!(*changes.borrow(), vec![210.0, 215.0, 205.0, 195.0, 190.0]);
    assert!(!runtime.host().render_plan().is_empty());

    // Escape dismisses the popup.
    runtime.handle_input(&key(NamedKey::Escape));
    runtime.build_frame().unwrap();
    assert!(runtime.host().render_plan().is_empty());

    // Reopen and verify clicking outside dismisses the popup.
    runtime.handle_input(&pointer(click_at, true, 3));
    runtime.handle_input(&pointer(click_at, false, 3));
    runtime.build_frame().unwrap();
    assert!(!runtime.host().render_plan().is_empty());

    runtime.handle_input(&pointer(Point::new(500.0, 300.0), true, 4));
    runtime.handle_input(&pointer(Point::new(500.0, 300.0), false, 4));
    runtime.build_frame().unwrap();
    assert!(runtime.host().render_plan().is_empty());
}

#[test]
fn resize_handle_drag_and_disabled_do_not_open_step_popup() {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let recorded = changes.clone();
    let mut runtime = mounted(
        ui::ResizeHandle::new(Axis::Column, 100.0, 50.0, 200.0)
            .on_resize(move |value| recorded.borrow_mut().push(value))
            .build(),
    );

    // Real drag (> 3px) updates value without opening step popup.
    runtime.handle_input(&pointer(Point::new(20.0, 10.0), true, 1));
    runtime.handle_input(&InputEvent::PointerMove(PointerEvent {
        contact: 1,
        kind: PointerKind::Mouse,
        position: Point::new(20.0, 25.0),
        buttons: 1,
        detail: PointerDetail::NOT_REPORTED,
    }));
    runtime.handle_input(&pointer(Point::new(20.0, 25.0), false, 1));
    runtime.build_frame().unwrap();
    assert_eq!(*changes.borrow(), vec![115.0]);
    assert!(runtime.host().render_plan().is_empty());

    // Dragging away (> 3px) and back to origin also does not open step popup.
    runtime.handle_input(&pointer(Point::new(20.0, 10.0), true, 2));
    runtime.handle_input(&InputEvent::PointerMove(PointerEvent {
        contact: 2,
        kind: PointerKind::Mouse,
        position: Point::new(20.0, 30.0),
        buttons: 1,
        detail: PointerDetail::NOT_REPORTED,
    }));
    runtime.handle_input(&InputEvent::PointerMove(PointerEvent {
        contact: 2,
        kind: PointerKind::Mouse,
        position: Point::new(20.0, 10.0),
        buttons: 1,
        detail: PointerDetail::NOT_REPORTED,
    }));
    runtime.handle_input(&pointer(Point::new(20.0, 10.0), false, 2));
    runtime.build_frame().unwrap();
    assert!(runtime.host().render_plan().is_empty());

    // Disabled handle ignores single-pointer click popup.
    let handle = runtime.tree().root().unwrap();
    runtime
        .tree_mut()
        .get_mut(handle)
        .unwrap()
        .semantics
        .disabled = true;
    runtime.handle_input(&pointer(Point::new(20.0, 10.0), true, 3));
    runtime.handle_input(&pointer(Point::new(20.0, 10.0), false, 3));
    runtime.build_frame().unwrap();
    assert!(runtime.host().render_plan().is_empty());
}

#[test]
fn dropdown_emits_listbox_options_active_descendant_and_updates_access_revision() {
    use aqua_core::Role;

    let mut runtime = mounted(
        ui::Dropdown::new("Engine")
            .options(vec![
                SelectOption::new("a", "Alpha"),
                SelectOption::new("b", "Beta").disabled(true),
                SelectOption::new("g", "Gamma"),
            ])
            .selected(0)
            .style(Style::new().width(px(220.0)).height(px(32.0)))
            .build(),
    );
    let owner = runtime.tree().root().unwrap();
    let initial = runtime
        .tree()
        .emit_semantics()
        .into_iter()
        .find(|node| node.node == owner)
        .unwrap();
    assert_eq!(initial.role, Role::ComboBox);
    assert_eq!(initial.label, "Alpha");
    assert_eq!(initial.expanded, Some(false));
    assert_eq!(initial.active_descendant, None);

    runtime.tree_mut().set_focused(Some(owner));
    let before_open = runtime.tree().access_values_revision();
    runtime.handle_input(&key(NamedKey::Enter));
    assert_ne!(runtime.tree().access_values_revision(), before_open);
    runtime.build_frame().unwrap();

    let open_semantics = runtime.tree().emit_semantics();
    let combo = open_semantics
        .iter()
        .find(|node| node.node == owner)
        .unwrap();
    assert_eq!(combo.expanded, Some(true));
    let listbox = open_semantics
        .iter()
        .find(|node| node.role == Role::ListBox)
        .expect("select popup should have Role::ListBox");
    let options: Vec<_> = listbox
        .children
        .iter()
        .map(|id| open_semantics.iter().find(|node| node.node == *id).unwrap())
        .collect();
    assert_eq!(options.len(), 3);
    assert!(options.iter().all(|node| node.role == Role::Option));
    assert!(options[0].selected);
    assert!(!options[1].selected);
    assert!(!options[2].selected);
    assert_eq!(listbox.active_descendant, Some(options[0].node));
    assert_eq!(combo.active_descendant, Some(options[0].node));

    let before_highlight = runtime.tree().access_values_revision();
    runtime.handle_input(&key(NamedKey::Down));
    runtime.build_frame().unwrap();
    assert_ne!(runtime.tree().access_values_revision(), before_highlight);

    let moved_semantics = runtime.tree().emit_semantics();
    let listbox_moved = moved_semantics
        .iter()
        .find(|node| node.role == Role::ListBox)
        .unwrap();
    let combo_moved = moved_semantics
        .iter()
        .find(|node| node.node == owner)
        .unwrap();
    let gamma = moved_semantics
        .iter()
        .find(|node| node.role == Role::Option && node.label == "Gamma")
        .unwrap();
    let alpha = moved_semantics
        .iter()
        .find(|node| node.role == Role::Option && node.label == "Alpha")
        .unwrap();
    assert!(gamma.selected);
    assert!(!alpha.selected);
    assert_eq!(listbox_moved.active_descendant, Some(gamma.node));
    assert_eq!(combo_moved.active_descendant, Some(gamma.node));

    let before_close = runtime.tree().access_values_revision();
    runtime.handle_input(&key(NamedKey::Escape));
    assert_ne!(runtime.tree().access_values_revision(), before_close);
    runtime.build_frame().unwrap();

    let closed_semantics = runtime.tree().emit_semantics();
    let closed_combo = closed_semantics
        .iter()
        .find(|node| node.node == owner)
        .unwrap();
    assert_eq!(closed_combo.expanded, Some(false));
    assert_eq!(closed_combo.active_descendant, None);
    assert!(closed_semantics
        .iter()
        .all(|node| node.role != Role::ListBox));
}

#[test]
fn popups_that_controls_open_point_at_the_code_that_built_the_control() {
    let built = [
        ui::Dropdown::new("Engine")
            .options(vec![SelectOption::new("a", "Alpha")])
            .build(),
        ui::ResizeHandle::new(Axis::Row, 200.0, 190.0, 215.0).build(),
    ];
    for control in built {
        let mut runtime = mounted(control);
        let owner = runtime.tree().root().unwrap();
        let declared = runtime.tree().origin(owner).unwrap();
        let before = runtime.tree().traverse().len();
        let rect = runtime.tree().rect(owner).unwrap();
        let at = Point::new(rect.x + 12.0, rect.y + 12.0);
        runtime.handle_input(&pointer(at, true, 1));
        runtime.handle_input(&pointer(at, false, 1));
        runtime.build_frame().unwrap();
        let nodes = runtime.tree().traverse();
        assert!(nodes.len() > before);
        assert_eq!(declared.file(), file!());
        for node in nodes {
            assert_eq!(runtime.tree().origin(node), Some(declared));
        }
    }
}
