#![cfg(target_arch = "wasm32")]

use aqua_core::shader::CompiledShader;
use aqua_gpu_ref::conformance::{cases, compare, Case, Session, Tolerance};
use aqua_gpu_ref::RefBackend;
use aqua_gpu_webgpu::{DeviceEvent, WebGpu};
use aqua_graph::PassKind;
use aqua_protocol::{FrameInputs, GpuBackend, GpuError, PresentHint, SurfaceId, SurfaceTarget};
use wasm_bindgen::{prelude::wasm_bindgen, JsCast, JsValue};
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};
use web_sys::HtmlCanvasElement;

wasm_bindgen_test_configure!(run_in_browser);

const EIGHT_BIT: Tolerance = Tolerance {
    interior: 6,
    soft: 16,
    edge: 64,
    edge_band: 2,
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

fn case(name: &str) -> Case {
    cases()
        .into_iter()
        .find(|case| case.name == name)
        .unwrap_or_else(|| panic!("the shared suite has a {name} case"))
}

async fn assert_renders(gpu: &mut WebGpu, surface: SurfaceId, case: &Case) {
    let mut reference = RefBackend::new();
    let expected = Session::new(&mut reference)
        .render_case(case)
        .expect("the reference renders the case");
    gpu.upload(case.uploads.clone())
        .expect("upload the case's textures");
    gpu.execute(&case.plan, &FrameInputs::new(surface))
        .expect("execute the case");
    let actual = gpu
        .read_pixels(surface)
        .await
        .expect("read the surface back");
    let comparison = compare(&case.plan, &expected, &actual, EIGHT_BIT);
    assert!(
        comparison.passed(),
        "{} on surface {}: {} samples over tolerance, first {:?}",
        case.name,
        surface.0,
        comparison.failing_samples,
        comparison.failures.first()
    );
}

#[wasm_bindgen_test]
async fn a_lost_device_is_replaced_and_every_surface_renders_again() {
    let mut gpu = WebGpu::new(canvas()).await.expect("browser WebGPU");
    let case = case("image_scaled_rounded_subrect");
    let shown = gpu
        .attach_canvas(case.plan.extent)
        .expect("attach the canvas");
    let offscreen = gpu
        .create_surface(SurfaceTarget::Offscreen(case.plan.extent))
        .expect("create an offscreen surface");
    assert_renders(&mut gpu, offscreen, &case).await;

    let submissions = gpu.submissions();
    gpu.inject_device_loss();
    assert_eq!(gpu.device_event().await, DeviceEvent::Lost);
    assert!(matches!(
        gpu.execute(&case.plan, &FrameInputs::new(offscreen)),
        Err(GpuError::DeviceFailure(_))
    ));
    assert_eq!(gpu.device_event().await, DeviceEvent::Replaced);
    assert!(submissions.needs_repaint());

    let report = gpu.recover().expect("recover onto the replacement device");
    assert_eq!(report.rebuilt_surfaces, 2);
    assert!(!submissions.needs_repaint());
    assert_renders(&mut gpu, shown, &case).await;
    gpu.present(shown, PresentHint::Vsync)
        .expect("present the canvas on the replacement device");
    assert_renders(&mut gpu, offscreen, &case).await;
}

#[wasm_bindgen_test]
async fn a_validation_error_fails_the_next_call_until_recovery_rebuilds() {
    let mut gpu = WebGpu::new(canvas()).await.expect("browser WebGPU");
    let mut broken = case("custom_invert_full_amount");
    for pass in &mut broken.plan.passes {
        if let PassKind::Custom(spec) = &mut pass.kind {
            spec.compiled = Some(CompiledShader {
                entry: "invert",
                dxbc: &[],
                spirv: &[],
                msl: "",
                wgsl: "@fragment fn invert() -> @location(0) vec4<f32> { return missing; }",
            });
        }
    }
    let surface = gpu
        .create_surface(SurfaceTarget::Offscreen(broken.plan.extent))
        .expect("create an offscreen surface");
    gpu.upload(broken.uploads.clone())
        .expect("upload the case's textures");
    gpu.execute(&broken.plan, &FrameInputs::new(surface))
        .expect("the browser reports shader errors asynchronously");
    assert_eq!(gpu.device_event().await, DeviceEvent::Faulted);

    let failure = gpu
        .execute(&broken.plan, &FrameInputs::new(surface))
        .expect_err("a faulted device refuses further frames");
    let GpuError::DeviceFailure(detail) = failure else {
        panic!("a fault is a device failure, got {failure:?}");
    };
    assert!(
        detail.contains(&format!(
            "validation error while executing a frame on surface {}",
            surface.0
        )),
        "the failure names the operation: {detail}"
    );

    let report = gpu.recover().expect("rebuild on the same device");
    assert_eq!(report.rebuilt_surfaces, 1);
    assert_renders(&mut gpu, surface, &case("solid_rect")).await;
}

#[wasm_bindgen(inline_js = r#"
export function retirement(canvas) {
    return canvas.getContext('webgpu').getConfiguration().device.lost
}
export async function released(retirement) {
    let reason
    retirement.then(info => { reason = info.reason })
    for (let frame = 0; frame < 60 && !reason; frame++) {
        await new Promise(requestAnimationFrame)
    }
    return reason === 'destroyed'
}
"#)]
extern "C" {
    fn retirement(canvas: &HtmlCanvasElement) -> JsValue;
    async fn released(retirement: JsValue) -> bool;
}

#[wasm_bindgen_test]
async fn closing_a_view_releases_its_device_while_the_page_keeps_the_canvas() {
    let target = canvas();
    for _ in 0..5 {
        let mut gpu = WebGpu::new(target.clone()).await.expect("browser WebGPU");
        gpu.attach_canvas(aqua_graph::Extent::new(48, 32))
            .expect("attach the canvas");
        let retired = retirement(&target);
        drop(gpu);
        assert!(
            released(retired).await,
            "the closed view still owns a WebGPU device"
        );
    }
    target.remove();
}
