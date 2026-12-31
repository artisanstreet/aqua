#![cfg(target_arch = "wasm32")]

use aqua_core::Rect;
use aqua_gpu_ref::conformance::cases::{build, hex, quad, stripes, STANDARD};
use aqua_gpu_ref::conformance::{compare, Case, Session, Tolerance};
use aqua_gpu_ref::RefBackend;
use aqua_gpu_webgpu::WebGpu;
use aqua_protocol::{FrameInputs, GpuBackend, PresentHint, SurfacePixels};
use wasm_bindgen::{prelude::wasm_bindgen, JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};
use web_sys::HtmlCanvasElement;

wasm_bindgen_test_configure!(run_in_browser);

const EIGHT_BIT: Tolerance = Tolerance {
    interior: 6,
    soft: 16,
    edge: 64,
    edge_band: 2,
};

const FRAMES_TO_LAND: usize = 120;

#[wasm_bindgen(inline_js = r#"
export function hide_webgpu() {
    Object.defineProperty(navigator, "gpu", { value: undefined, configurable: true });
}
export function next_frame() {
    return new Promise((resolve) => requestAnimationFrame(() => resolve()));
}
export function shown(canvas) {
    const copy = document.createElement("canvas");
    copy.width = canvas.width;
    copy.height = canvas.height;
    const context = copy.getContext("2d");
    context.drawImage(canvas, 0, 0);
    return new Uint8Array(context.getImageData(0, 0, copy.width, copy.height).data);
}
"#)]
extern "C" {
    fn hide_webgpu();
    fn next_frame() -> js_sys::Promise;
    fn shown(canvas: &HtmlCanvasElement) -> Vec<u8>;
}

fn canvas() -> HtmlCanvasElement {
    let document = web_sys::window()
        .and_then(|window| window.document())
        .expect("the harness runs in a browser document");
    let canvas = document
        .create_element("canvas")
        .expect("create a canvas")
        .dyn_into::<HtmlCanvasElement>()
        .expect("a canvas element");
    document
        .body()
        .expect("the harness document has a body")
        .append_child(&canvas)
        .expect("attach the canvas");
    canvas
}

fn scene(name: &str, color: &str) -> Case {
    let mut commands = stripes(STANDARD);
    commands.push(quad(10.0, 10.0, 60.0, 40.0, color, 1.0, 0.0, 0.0));
    build(name, STANDARD, hex("#101820", 1.0), &commands)
}

fn assert_shown(canvas: &HtmlCanvasElement, case: &Case) {
    let expected = Session::new(&mut RefBackend::new())
        .render_case(case)
        .expect("the reference renders the case");
    let actual = SurfacePixels {
        extent: STANDARD,
        rgba8: shown(canvas),
    };
    let comparison = compare(&case.plan, &expected, &actual, EIGHT_BIT);
    assert!(
        comparison.passed(),
        "{}: {} samples over tolerance, first {:?}",
        case.name,
        comparison.failing_samples,
        comparison.failures.first()
    );
}

async fn landed(gpu: &WebGpu) {
    for _ in 0..FRAMES_TO_LAND {
        if !gpu.submissions().pending() {
            return;
        }
        JsFuture::from(next_frame())
            .await
            .map(|_: JsValue| ())
            .expect("the browser draws another frame");
    }
    panic!("a presented WebGL2 frame never finished, so the page would wait for it forever");
}

#[wasm_bindgen_test]
async fn without_webgpu_the_page_keeps_showing_new_frames() {
    hide_webgpu();
    let page = canvas();
    let mut gpu = WebGpu::new(page.clone()).await.expect("browser WebGL2");
    assert_eq!(gpu.capabilities().backend, "WebGL2");
    let surface = gpu.attach_canvas(STANDARD).expect("attach the canvas");
    let whole: Rect = STANDARD.bounds();
    let first = scene("first", "#dd0030");
    gpu.upload(first.uploads.clone())
        .expect("upload the case's textures");
    gpu.execute(&first.plan, &FrameInputs::new(surface))
        .expect("draw straight into the canvas");
    gpu.present(surface, PresentHint::Vsync)
        .expect("present the frame");
    assert_shown(&page, &first);
    landed(&gpu).await;

    for (name, color) in [("second", "#20c090"), ("third", "#ece030")] {
        let next = scene(name, color);
        gpu.execute_damaged(&next.plan, &FrameInputs::new(surface), &[whole])
            .expect("draw the retained copy and show it");
        gpu.present(surface, PresentHint::Vsync)
            .expect("present the frame");
        assert_shown(&page, &next);
        landed(&gpu).await;
    }
}
