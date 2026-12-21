#![cfg(all(target_arch = "wasm32", target_os = "unknown"))]

use aqua::ui::{Container, Text, TextInput};
use aqua::web::{prepare, BrowserApp};
use aqua::{App, UiApp};
use wasm_bindgen::JsCast;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};
use web_sys::{Element, HtmlCanvasElement, HtmlInputElement, HtmlTextAreaElement};

wasm_bindgen_test_configure!(run_in_browser);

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
        Container::column()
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
