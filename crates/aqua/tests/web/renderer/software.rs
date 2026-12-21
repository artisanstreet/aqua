use aqua::style::{Oklch, Style};
use aqua::ui::Container;
use aqua::web::prepare_with_worker;
use aqua::{px, App, UiApp};
use wasm_bindgen::{prelude::wasm_bindgen, JsCast};
use wasm_bindgen_futures::JsFuture;
use wasm_bindgen_test::wasm_bindgen_test;
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, Url};

#[wasm_bindgen(inline_js = r#"
let previousGpu, send, packets, broken
export function intercept() {
    previousGpu = Object.getOwnPropertyDescriptor(navigator, 'gpu')
    Object.defineProperty(navigator, 'gpu', {value: undefined, configurable: true})
    send = Worker.prototype.postMessage
    packets = 0
    broken = false
    Worker.prototype.postMessage = function(value, ...options) {
        if (value instanceof Uint8Array) {
            packets++
            if (broken) throw new DOMException('Frame transfer refused', 'DataCloneError')
        }
        return send.call(this, value, ...options)
    }
}
export function sent() { return packets }
export function rejectTransfer() { broken = true }
export function restore() {
    Worker.prototype.postMessage = send
    if (previousGpu) Object.defineProperty(navigator, 'gpu', previousGpu)
    else delete navigator.gpu
}
"#)]
extern "C" {
    fn intercept();
    fn sent() -> u32;
    #[wasm_bindgen(js_name = rejectTransfer)]
    fn reject_transfer();
    fn restore();
}

async fn wait_for_color(canvas: &HtmlCanvasElement, width: u32, channel: usize) {
    let window = web_sys::window().unwrap();
    let expected = (f64::from(width) * window.device_pixel_ratio()).round() as u32;
    let context: CanvasRenderingContext2d = canvas
        .get_context("2d")
        .unwrap()
        .unwrap()
        .dyn_into()
        .unwrap();
    for _ in 0..120 {
        let next = js_sys::Promise::new(&mut |resolve, _| {
            window.request_animation_frame(&resolve).unwrap();
        });
        JsFuture::from(next).await.unwrap();
        if canvas.width() == expected {
            let color = context.get_image_data(8.0, 8.0, 1.0, 1.0).unwrap().data();
            if color[channel] > 245
                && color[(channel + 1) % 3] < 10
                && color[(channel + 2) % 3] < 10
            {
                return;
            }
        }
    }
    panic!(
        "No frame of width {expected} with primary channel {channel} arrived after {} packets",
        sent()
    );
}

#[wasm_bindgen_test]
async fn cpu_frames_resize_in_a_worker_and_replay_on_the_page_after_transfer_fails() {
    let document = web_sys::window().unwrap().document().unwrap();
    let canvas: HtmlCanvasElement = document
        .create_element("canvas")
        .unwrap()
        .dyn_into()
        .unwrap();
    canvas
        .set_attribute("style", "width:72px;height:40px;display:block")
        .unwrap();
    document.body().unwrap().append_child(&canvas).unwrap();
    let module = Url::new_with_base(
        "./wasm-bindgen-test.js",
        &document.base_uri().unwrap().unwrap(),
    )
    .unwrap();
    let aqua = App::new().into_runtime().unwrap();
    let mut ui = UiApp::new(aqua.fonts().clone(), aqua.runs().clone());
    let (color, update) = ui.scope().signal("#ff0000");
    ui.mount_reactive((color,), |(hex,)| {
        Container::new()
            .style(
                Style::new()
                    .width(px(150.0))
                    .height(px(40.0))
                    .background(Oklch::from_hex(hex).unwrap()),
            )
            .build()
    })
    .unwrap();
    intercept();
    let app = prepare_with_worker(canvas.clone(), &module)
        .await
        .unwrap()
        .run(aqua, ui, "Paint".to_owned())
        .unwrap();
    wait_for_color(&canvas, 72, 0).await;
    let first = sent();
    update.set("#00ff00");
    canvas.style().set_property("width", "96px").unwrap();
    wait_for_color(&canvas, 96, 1).await;
    let resized = sent();
    reject_transfer();
    update.set("#0000ff");
    canvas.style().set_property("width", "104px").unwrap();
    wait_for_color(&canvas, 104, 2).await;
    let failed = sent();
    update.set("#ff0000");
    canvas.style().set_property("width", "112px").unwrap();
    wait_for_color(&canvas, 112, 0).await;
    let recovered = sent();
    drop(app);
    restore();
    canvas.remove();
    assert!(
        first > 0 && resized > first,
        "The first frame and resize must run off the page"
    );
    assert_eq!(failed, resized + 1);
    assert_eq!(recovered, failed);
}
