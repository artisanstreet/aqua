use std::cell::RefCell;
use std::rc::Rc;

use aqua_core::{
    DisplayItem, InputEvent, Key, KeyEvent, Modifiers, NamedKey, Point, PointerButton,
    PointerDetail, PointerEvent, PointerKind, Rect,
};
use aqua_runtime::{PopupOptions, Runtime};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::ui;
use aqua_ui::overlay::{CloseReason, PopupSurface};
use aqua_ui::style::{px, Style};

type Log = Rc<RefCell<Vec<String>>>;

fn press(app: &mut Runtime, at: Point) {
    let pointer = |buttons| PointerEvent {
        contact: 0,
        kind: PointerKind::Mouse,
        position: at,
        buttons,
        detail: PointerDetail::NOT_REPORTED,
    };
    app.handle_input(&InputEvent::PointerDown(pointer(1), PointerButton::Primary));
    app.handle_input(&InputEvent::PointerUp(pointer(0), PointerButton::Primary));
    app.build_frame().unwrap();
}

fn opened(log: &Log) -> Runtime {
    let mut app = Runtime::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| ui::Container::new().build()).unwrap();
    app.set_viewport(200.0, 100.0, 1.0);
    app.set_popup_surface(PopupSurface::Native {
        screen: Rect::from_edges(-300.0, -300.0, 900.0, 900.0),
    });
    app.build_frame().unwrap();
    let owner = app.tree().root().unwrap();
    let chosen = log.clone();
    let closed = log.clone();
    let mut options = PopupOptions::menu().at(Point::new(100.0, 90.0));
    options.on_close = Some(Rc::new(move |reason: CloseReason| {
        closed.borrow_mut().push(format!("{reason:?}"));
    }));
    app.open_popup(
        owner,
        ui::Container::new()
            .style(Style::new().width(px(120.0)).height(px(80.0)))
            .child(
                ui::Button::builder()
                    .style(Style::new().width(px(120.0)).height(px(80.0)))
                    .on_activate(move || chosen.borrow_mut().push("chosen".into()))
                    .child(ui::Text::builder().arg("Duplicate").build())
                    .build(),
            )
            .build(),
        options,
    )
    .unwrap();
    app.build_frame().unwrap();
    app
}

#[test]
fn a_detached_menu_hands_over_exactly_its_own_items_and_takes_clicks_outside_the_window() {
    let log = Log::default();
    let mut app = opened(&log);
    let popups = app.detached_popups();
    assert_eq!(popups.len(), 1);
    let popup = &popups[0];
    assert!(popup.bounds.bottom() > 100.0);
    assert!(popup.ink.x <= popup.bounds.x && popup.ink.bottom() >= popup.bounds.bottom());
    let texts = |items: &mut dyn Iterator<Item = &DisplayItem>| {
        items
            .filter(|item| matches!(item, DisplayItem::Text { .. }))
            .count()
    };
    assert_eq!(texts(&mut popup.items.iter().map(|(_, item)| item)), 1);
    assert!(popup.items.len() <= app.scene().ordered().count());
    press(&mut app, Point::new(popup.bounds.x + 10.0, 150.0));
    assert!(log.borrow().iter().any(|line| line == "chosen"));
}

#[test]
fn escape_and_losing_the_window_close_a_detached_menu_but_leave_one_inside_open() {
    let log = Log::default();
    let mut app = opened(&log);
    app.handle_input(&InputEvent::KeyDown(KeyEvent {
        key: Key::Named(NamedKey::Escape),
        modifiers: Modifiers::NONE,
        repeat: false,
    }));
    app.build_frame().unwrap();
    assert_eq!(log.borrow().as_slice(), ["Escape"]);
    assert!(app.detached_popups().is_empty());

    let log = Log::default();
    let mut app = opened(&log);
    assert!(app.dismiss_detached_popups());
    assert_eq!(log.borrow().as_slice(), ["OutsidePress"]);

    let log = Log::default();
    let mut app = opened(&log);
    app.set_viewport(600.0, 600.0, 1.0);
    app.build_frame().unwrap();
    assert!(app.detached_popups().is_empty());
    assert!(!app.dismiss_detached_popups());
    assert!(log.borrow().is_empty());
}

#[test]
fn keyboard_navigation_and_accessibility_stay_with_the_owner_of_a_detached_item() {
    let log = Log::default();
    let mut app = opened(&log);
    let (owner, focused, nodes) = app.a11y_nodes().unwrap();
    assert_ne!(focused, owner);
    let focused_item = nodes
        .iter()
        .find(|item| item.semantic.node == focused)
        .unwrap();
    assert!(focused_item.bounds.unwrap().bottom() > 100.0);
    let enter = KeyEvent {
        key: Key::Named(NamedKey::Enter),
        modifiers: Modifiers::NONE,
        repeat: false,
    };
    app.handle_input(&InputEvent::KeyDown(enter));
    app.handle_input(&InputEvent::KeyUp(enter));
    app.build_frame().unwrap();
    assert_eq!(log.borrow().as_slice(), ["chosen"]);
    assert!(app.dismiss_detached_popups());
    app.build_frame().unwrap();
    let (root, restored, remaining) = app.a11y_nodes().unwrap();
    assert_eq!((root, restored), (owner, owner));
    assert!(!remaining.iter().any(|item| item.semantic.node == focused));
}

#[test]
fn losing_a_native_surface_lays_out_the_same_open_menu_inside_the_safe_area() {
    let log = Log::default();
    let mut app = opened(&log);
    let popup = app.detached_popups()[0].overlay;
    let root = app.host().popup_root(popup).unwrap();
    let focused = app.tree().focused();
    app.set_popup_uncontained(popup, true).unwrap();
    app.set_overlay_insets(aqua_core::geometry::Insets {
        top: 4.0,
        right: 8.0,
        bottom: 12.0,
        left: 0.0,
    });
    app.set_popup_surface(PopupSurface::Clamped);
    app.set_viewport(110.0, 88.0, 1.0);
    app.build_frame().unwrap();
    let safe = app.overlay_area();
    let bounds = app.tree().rect(root).unwrap();
    assert!(bounds.x >= safe.x && bounds.y >= safe.y);
    assert!(
        bounds.right() <= safe.right() && bounds.bottom() <= safe.bottom(),
        "{bounds:?} inside {safe:?}"
    );
    assert!(app.detached_popups().is_empty());
    assert_eq!(app.tree().focused(), focused);
    app.set_viewport(600.0, 500.0, 1.0);
    app.build_frame().unwrap();
    let restored = app.tree().rect(root).unwrap();
    assert_eq!(restored.size(), aqua_core::Size::new(120.0, 80.0));
    assert!(log.borrow().is_empty());
}
