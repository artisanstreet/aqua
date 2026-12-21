use std::cell::Cell;
use std::rc::Rc;

use aqua_core::{InputEvent, Point, PointerButton, PointerDetail, PointerEvent, PointerKind};
use aqua_runtime::{PopupOptions, Runtime};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::ui::{Button, Container};
use aqua_ui::element::Element;
use aqua_ui::style::{px, Style};

fn sheet(width: f32, height: f32, closes: &Rc<Cell<u32>>) -> Element {
    let closes = Rc::clone(closes);
    Container::new()
        .style(Style::new().width(px(width)).height(px(height)))
        .child(
            Button::builder()
                .style(
                    Style::new()
                        .absolute_at(None, Some(0.0), Some(0.0), None)
                        .width(px(20.0))
                        .height(px(20.0)),
                )
                .on_activate(move || closes.set(closes.get() + 1))
                .build()
                .debug_selector("close"),
        )
        .build()
}

#[test]
fn a_resized_modal_takes_presses_across_its_new_size() {
    let closes = Rc::new(Cell::new(0));
    let mut app = Runtime::new(SharedFonts::new(), SharedRuns::new());
    app.set_viewport(200.0, 120.0, 1.0);
    app.mount(|_| Container::new().build()).unwrap();
    app.build_frame().unwrap();
    let owner = app.tree().root().unwrap();
    let mut options = PopupOptions::dialog().at(Point::ZERO);
    options.placement.centered = false;
    options.placement.margin = 0.0;
    let popup = app
        .open_popup(owner, sheet(200.0, 120.0, &closes), options)
        .unwrap();
    app.build_frame().unwrap();

    for (press, (width, height)) in (1..).zip([(400.0, 240.0), (100.0, 60.0), (200.0, 120.0)]) {
        app.set_viewport(width, height, 1.0);
        app.refresh_popup(popup, sheet(width, height, &closes))
            .unwrap();
        app.build_frame().unwrap();
        let close = app.find_debug_selector("close").unwrap();
        let at = app.tree().visual_rect(close).unwrap().center();
        let pointer = PointerEvent {
            contact: 1,
            kind: PointerKind::Mouse,
            position: at,
            buttons: 1,
            detail: PointerDetail::NOT_REPORTED,
        };
        app.handle_input(&InputEvent::PointerDown(pointer, PointerButton::Primary));
        app.handle_input(&InputEvent::PointerUp(pointer, PointerButton::Primary));
        assert_eq!(closes.get(), press, "close at {width}x{height}");
    }
}
