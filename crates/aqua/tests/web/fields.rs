#![cfg(all(target_arch = "wasm32", target_os = "unknown"))]

use aqua::style::Style;
use aqua::ui::{Button, Container, Text, TextInput};
use aqua::web::{prepare, BrowserApp};
use aqua::{px, App, UiApp};
use wasm_bindgen::JsCast;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};
use web_sys::{
    Element, HtmlCanvasElement, HtmlElement, HtmlInputElement, HtmlTextAreaElement, PointerEvent,
    PointerEventInit,
};

wasm_bindgen_test_configure!(run_in_browser);

#[path = "renderer/motion.rs"]
mod motion;
#[path = "renderer/software.rs"]
mod software;

async fn editors(parent: &Element) -> (BrowserApp<UiApp>, HtmlCanvasElement) {
    let document = parent.owner_document().unwrap();
    let canvas: HtmlCanvasElement = document
        .create_element("canvas")
        .unwrap()
        .dyn_into()
        .unwrap();
    canvas
        .set_attribute("style", "width:320px;height:180px;display:block")
        .unwrap();
    parent.append_child(&canvas).unwrap();
    let aqua = App::new().into_runtime().unwrap();
    let mut ui = UiApp::new(aqua.fonts().clone(), aqua.runs().clone());
    ui.mount(|scope| {
        let title = scope.signal("Title".to_owned());
        let notes = scope.signal("First\nSecond".to_owned());
        let update = notes.1;
        let command = |value: char| {
            Button::builder()
                .styles([Style::new().width(px(120.0)).height(px(32.0))])
                .on_activate(move || update.update(|text| text.push(value)))
                .child(Text::new(value.to_string()).build())
                .build()
        };
        Container::column()
            .child(command('!'))
            .child(command('?'))
            .child(TextInput::new(title).build())
            .child(Text::input().multiline(true).bind(notes).build())
            .build()
    })
    .unwrap();
    let app = prepare(canvas.clone())
        .await
        .unwrap()
        .run(aqua, ui, "Edit".to_owned())
        .unwrap();
    app.tick_for_test();
    (app, canvas)
}

fn control<T: JsCast>(root: &Element, selector: &str) -> T {
    root.query_selector(selector)
        .unwrap()
        .unwrap()
        .dyn_into()
        .unwrap()
}

#[wasm_bindgen_test]
async fn switching_between_editors_preserves_their_text_and_focus() {
    let document = web_sys::window().unwrap().document().unwrap();
    let (app, canvas) = editors(&document.body().unwrap()).await;
    let host = canvas.parent_element().unwrap();
    let title: HtmlInputElement = control(&host, "input");
    let notes: HtmlTextAreaElement = control(&host, "textarea");
    title.focus().unwrap();
    app.tick_for_test();
    notes.focus().unwrap();
    app.tick_for_test();
    assert_eq!(document.active_element().as_ref(), Some(notes.as_ref()));
    assert!(title.is_connected());
    assert_eq!(title.value(), "Title");
    assert_eq!(notes.value(), "First\nSecond");
    title.focus().unwrap();
    app.tick_for_test();
    assert_eq!(document.active_element().as_ref(), Some(title.as_ref()));
    assert_eq!(notes.value(), "First\nSecond");
    drop(app);
    canvas.remove();
}

#[wasm_bindgen_test]
async fn a_transformed_parent_keeps_the_mirror_over_the_canvas() {
    let document = web_sys::window().unwrap().document().unwrap();
    let parent = document.create_element("div").unwrap();
    parent
        .set_attribute(
            "style",
            "transform: translate(23px,18px) scale(1.25);transform-origin:0 0",
        )
        .unwrap();
    document.body().unwrap().append_child(&parent).unwrap();
    let (app, canvas) = editors(&parent).await;
    let mirror: Element = control(&parent, "[data-aqua-mirror]");
    let bounds = mirror.get_bounding_client_rect();
    let content = canvas.get_bounding_client_rect();
    assert!((bounds.left() - content.left()).abs() < 0.5);
    assert!((bounds.top() - content.top()).abs() < 0.5);
    assert!((bounds.width() - content.width()).abs() < 0.5);
    assert!((bounds.height() - content.height()).abs() < 0.5);
    drop(app);
    parent.remove();
}

fn tap_button(first: &HtmlElement, canvas: &HtmlCanvasElement) -> (PointerEventInit, bool) {
    let bounds = first.get_bounding_client_rect();
    let tap = PointerEventInit::new();
    tap.set_bubbles(true);
    tap.set_cancelable(true);
    tap.set_client_x((bounds.x() + bounds.width() / 2.0) as i32);
    tap.set_client_y((bounds.y() + bounds.height() / 2.0) as i32);
    tap.set_is_primary(true);
    tap.set_pointer_id(1);
    tap.set_pointer_type("touch");
    tap.set_buttons(1);
    let compatibility_mouse = first
        .dispatch_event(&PointerEvent::new_with_event_init_dict("pointerdown", &tap).unwrap())
        .unwrap();
    tap.set_buttons(0);
    canvas
        .dispatch_event(&PointerEvent::new_with_event_init_dict("pointerup", &tap).unwrap())
        .unwrap();
    (tap, compatibility_mouse)
}

#[wasm_bindgen_test]
async fn a_tap_does_not_refocus_or_activate_a_replacement_control_after_a_frame() {
    let document = web_sys::window().unwrap().document().unwrap();
    let (app, canvas) = editors(&document.body().unwrap()).await;
    let host = canvas.parent_element().unwrap();
    let first: HtmlElement = control(&host, "button");
    let other: HtmlElement = control(&host, "button + button");
    let result: HtmlTextAreaElement = control(&host, "textarea");
    let title: HtmlInputElement = control(&host, "input");
    let (tap, compatibility_mouse) = tap_button(&first, &canvas);
    app.tick_for_test();
    assert_eq!(result.value(), "First\nSecond!");
    title.focus().unwrap();
    app.tick_for_test();
    if compatibility_mouse {
        other.focus().unwrap();
    }
    tap.set_detail(1);
    other
        .dispatch_event(&PointerEvent::new_with_event_init_dict("click", &tap).unwrap())
        .unwrap();
    app.tick_for_test();
    assert_eq!(document.active_element().as_ref(), Some(title.as_ref()));
    assert_eq!(result.value(), "First\nSecond!");
    other.click();
    app.tick_for_test();
    assert_eq!(result.value(), "First\nSecond!?");
    drop(app);
    canvas.remove();
}

#[wasm_bindgen_test]
async fn a_touch_without_a_browser_click_leaves_assistive_activation_available() {
    let document = web_sys::window().unwrap().document().unwrap();
    let (app, canvas) = editors(&document.body().unwrap()).await;
    let host = canvas.parent_element().unwrap();
    let first: HtmlElement = control(&host, "button");
    let other: HtmlElement = control(&host, "button + button");
    let result: HtmlTextAreaElement = control(&host, "textarea");
    tap_button(&first, &canvas);
    other.click();
    app.tick_for_test();
    assert_eq!(result.value(), "First\nSecond!?");
    drop(app);
    canvas.remove();
}

#[wasm_bindgen_test]
async fn removing_the_attachment_above_a_message_keeps_the_keyboard_in_the_message() {
    let document = web_sys::window().unwrap().document().unwrap();
    let canvas: HtmlCanvasElement = document.create_element("canvas").unwrap().unchecked_into();
    canvas
        .set_attribute("style", "width:320px;height:180px;display:block")
        .unwrap();
    document.body().unwrap().append_child(&canvas).unwrap();
    let aqua = App::new().into_runtime().unwrap();
    let mut ui = UiApp::new(aqua.fonts().clone(), aqua.runs().clone());
    let message = || {
        Text::new("Keep typing")
            .editable(true)
            .multiline(true)
            .build()
            .with_key("message")
            .focusable(true)
    };
    ui.mount(|_| {
        Container::column()
            .child(Text::new("Photo").build().with_key("photo"))
            .child(message())
            .build()
    })
    .unwrap();
    let app = prepare(canvas.clone())
        .await
        .unwrap()
        .run(aqua, ui, "Compose".to_owned())
        .unwrap();
    app.tick_for_test();
    let host = canvas.parent_element().unwrap();
    let field: HtmlTextAreaElement = control(&host, "textarea");
    field.focus().unwrap();
    app.tick_for_test();
    assert_eq!(document.active_element().as_ref(), Some(field.as_ref()));
    app.with_app(|ui, aqua, id| {
        ui.refresh(vec![Container::column().child(message()).build()])
            .unwrap();
        aqua.dispatch_input(
            ui,
            id,
            &aqua_core::InputEvent::TextInput { text: "!".into() },
        );
    });
    app.tick_for_test();
    assert!(!host.text_content().unwrap().contains("Photo"));
    assert_eq!(document.active_element().as_ref(), Some(field.as_ref()));
    drop(app);
    canvas.remove();
}

#[wasm_bindgen_test]
async fn a_queued_scroll_or_click_after_the_app_closes_does_not_call_released_handlers() {
    use std::cell::Cell;
    use std::rc::Rc;
    use wasm_bindgen::closure::Closure;
    use web_sys::Event;

    let window = web_sys::window().unwrap();
    let document = window.document().unwrap();
    let (app, canvas) = editors(&document.body().unwrap()).await;
    let host = canvas.parent_element().unwrap();
    let field: HtmlTextAreaElement = control(&host, "textarea");
    let button: HtmlElement = control(&host, "button");
    drop(app);
    canvas.remove();

    let errors = Rc::new(Cell::new(0));
    let listener = Closure::<dyn FnMut(Event)>::new({
        let errors = Rc::clone(&errors);
        move |event: Event| {
            errors.set(errors.get() + 1);
            event.prevent_default();
        }
    });
    window
        .add_event_listener_with_callback("error", listener.as_ref().unchecked_ref())
        .unwrap();
    field
        .dispatch_event(&Event::new("scroll").unwrap())
        .unwrap();
    button.click();
    window
        .remove_event_listener_with_callback("error", listener.as_ref().unchecked_ref())
        .unwrap();
    assert_eq!(errors.get(), 0);
}
