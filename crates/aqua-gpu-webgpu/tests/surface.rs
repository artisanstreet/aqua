#![cfg(target_arch = "wasm32")]

use aqua_core::Rect;
use aqua_gpu_ref::conformance::cases::{build, hex, quad, stripes, STANDARD};
use aqua_gpu_ref::conformance::{compare, Case, Session, Tolerance};
use aqua_gpu_ref::RefBackend;
use aqua_gpu_webgpu::WebGpu;
use aqua_protocol::{
    FrameInputs, GpuBackend, GpuError, PresentHint, SurfaceId, SurfacePixels, SurfaceTarget,
};
use wasm_bindgen::JsCast;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};
use web_sys::HtmlCanvasElement;

wasm_bindgen_test_configure!(run_in_browser);

const EIGHT_BIT: Tolerance = Tolerance {
    interior: 6,
    soft: 16,
    edge: 64,
    edge_band: 2,
};

const DAMAGE: Rect = Rect {
    x: 8.0,
    y: 8.0,
    w: 34.0,
    h: 24.0,
};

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

fn scene(name: &str, inside: &str, outside: &str) -> Case {
    let mut commands = stripes(STANDARD);
    commands.extend([
        quad(10.0, 10.0, 30.0, 20.0, inside, 1.0, 0.0, 0.0),
        quad(60.0, 40.0, 24.0, 20.0, outside, 1.0, 0.0, 0.0),
    ]);
    build(name, STANDARD, hex("#101820", 1.0), &commands)
}

fn reference(case: &Case) -> SurfacePixels {
    let mut reference = RefBackend::new();
    Session::new(&mut reference)
        .render_case(case)
        .expect("the reference renders the case")
}

fn spliced(outside: &SurfacePixels, inside: &SurfacePixels, region: Rect) -> SurfacePixels {
    let width = outside.extent.width as usize;
    let contains = |index: usize| {
        let (x, y) = ((index % width) as f32, (index / width) as f32);
        x >= region.x && x < region.right() && y >= region.y && y < region.bottom()
    };
    SurfacePixels {
        extent: outside.extent,
        rgba8: outside
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .zip(inside.rgba8.as_chunks::<4>().0)
            .enumerate()
            .flat_map(|(index, (outside, inside))| match contains(index) {
                true => *inside,
                false => *outside,
            })
            .collect(),
    }
}

async fn assert_shows(gpu: &mut WebGpu, surface: SurfaceId, case: &Case, expected: &SurfacePixels) {
    let actual = gpu
        .read_pixels(surface)
        .await
        .expect("read the surface back");
    let comparison = compare(&case.plan, expected, &actual, EIGHT_BIT);
    assert!(
        comparison.passed(),
        "{} on surface {}: {} samples over tolerance, first {:?}",
        case.name,
        surface.0,
        comparison.failing_samples,
        comparison.failures.first()
    );
}

fn full() -> Rect {
    STANDARD.bounds()
}

#[wasm_bindgen_test]
async fn a_damaged_frame_repaints_only_the_damage_on_an_offscreen_surface() {
    let mut gpu = WebGpu::new(canvas()).await.expect("browser WebGPU");
    let before = scene("before", "#dd0030", "#4060e0");
    let after = scene("after", "#20c090", "#ece030");
    let surface = gpu
        .create_surface(SurfaceTarget::Offscreen(STANDARD))
        .expect("create an offscreen surface");
    gpu.upload(before.uploads.clone())
        .expect("upload the case's textures");
    assert_eq!(gpu.repaint_bounds(surface, &[DAMAGE]), Some(full()));

    gpu.execute_damaged(&before.plan, &FrameInputs::new(surface), &[DAMAGE])
        .expect("a surface without a retained frame repaints everything");
    assert_shows(&mut gpu, surface, &before, &reference(&before)).await;
    assert_eq!(gpu.repaint_bounds(surface, &[DAMAGE]), Some(DAMAGE));

    gpu.execute_damaged(&after.plan, &FrameInputs::new(surface), &[DAMAGE])
        .expect("repaint the damage");
    let expected = spliced(&reference(&before), &reference(&after), DAMAGE);
    assert_shows(&mut gpu, surface, &after, &expected).await;
}

#[wasm_bindgen_test]
async fn canvas_frames_paint_the_canvas_directly_and_damaged_frames_repaint_the_retained_copy() {
    let mut gpu = WebGpu::new(canvas()).await.expect("browser WebGPU");
    let before = scene("before", "#dd0030", "#4060e0");
    let after = scene("after", "#20c090", "#ece030");
    let shown = gpu.attach_canvas(STANDARD).expect("attach the canvas");
    gpu.upload(before.uploads.clone())
        .expect("upload the case's textures");

    gpu.execute(&before.plan, &FrameInputs::new(shown))
        .expect("draw a full frame into the canvas");
    assert_shows(&mut gpu, shown, &before, &reference(&before)).await;
    gpu.present(shown, PresentHint::Vsync)
        .expect("present the canvas frame");
    assert!(matches!(
        gpu.read_pixels(shown).await,
        Err(GpuError::Unsupported(_))
    ));
    assert_eq!(gpu.repaint_bounds(shown, &[DAMAGE]), Some(full()));

    gpu.execute_damaged(&before.plan, &FrameInputs::new(shown), &[DAMAGE])
        .expect("rebuild the retained copy");
    assert_shows(&mut gpu, shown, &before, &reference(&before)).await;
    gpu.present(shown, PresentHint::Vsync)
        .expect("copy the retained frame to the canvas");
    assert_eq!(gpu.repaint_bounds(shown, &[DAMAGE]), Some(DAMAGE));

    gpu.execute_damaged(&after.plan, &FrameInputs::new(shown), &[DAMAGE])
        .expect("repaint the damage");
    let expected = spliced(&reference(&before), &reference(&after), DAMAGE);
    assert_shows(&mut gpu, shown, &after, &expected).await;
    gpu.present(shown, PresentHint::Vsync)
        .expect("copy the repainted frame to the canvas");
}
