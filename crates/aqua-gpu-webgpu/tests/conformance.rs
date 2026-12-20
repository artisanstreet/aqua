#![cfg(target_arch = "wasm32")]

use std::collections::HashMap;

use aqua_core::shader::CompiledShader;
use aqua_gpu_ref::conformance::Case;
use aqua_gpu_ref::conformance::{
    all_cases, compare, requirements, Session, SuiteConfig, Tolerance,
};
use aqua_gpu_ref::kernels::INVERT;
use aqua_gpu_ref::RefBackend;
use aqua_gpu_webgpu::WebGpu;
use aqua_graph::PassKind;
use aqua_protocol::{FrameInputs, GpuBackend, SurfaceTarget};
use wasm_bindgen::JsCast;
use wasm_bindgen_test::{console_log, wasm_bindgen_test, wasm_bindgen_test_configure};
use web_sys::HtmlCanvasElement;

wasm_bindgen_test_configure!(run_in_browser);

const EIGHT_BIT: Tolerance = Tolerance {
    interior: 6,
    soft: 16,
    edge: 64,
    edge_band: 2,
};

const INVERT_WGSL: &str = "
@group(0) @binding(0) var<uniform> parameters: vec4<f32>;
@group(0) @binding(16) var input0: texture_2d<f32>;

@fragment
fn invert(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let color = textureLoad(input0, vec2<i32>(position.xy), 0);
    if (color.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    let straight = color.rgb / color.a;
    let flipped = straight + (1.0 - 2.0 * straight) * saturate(parameters.x);
    return vec4<f32>(flipped * color.a, color.a);
}
";

fn translated(mut case: Case) -> Case {
    for pass in &mut case.plan.passes {
        if let PassKind::Custom(spec) = &mut pass.kind
            && spec.name == INVERT
        {
            spec.compiled = Some(CompiledShader {
                entry: "invert",
                dxbc: &[],
                spirv: &[],
                msl: "",
                wgsl: INVERT_WGSL,
            });
        }
    }
    case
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

#[wasm_bindgen_test]
async fn every_shared_case_matches_the_reference() {
    let mut gpu = WebGpu::new(canvas()).await.expect("browser WebGPU");
    let capabilities = gpu.capabilities().clone();
    console_log!(
        "adapter {} on {}",
        capabilities.adapter,
        capabilities.backend
    );
    let mut reference = RefBackend::new();
    let mut expected = Session::new(&mut reference);
    let config = SuiteConfig {
        tolerance: EIGHT_BIT,
        ..SuiteConfig::default()
    };
    let mut surfaces = HashMap::new();
    let mut failures = Vec::new();
    let mut compared = 0;
    for case in all_cases(&config).into_iter().map(translated) {
        if let Some(missing) = requirements(&case.plan)
            .into_iter()
            .find(|requirement| !requirement.offered_by(&capabilities.features))
        {
            failures.push(format!("{}: not offered: {}", case.name, missing.name()));
            continue;
        }
        let reference = expected
            .render_case(&case)
            .unwrap_or_else(|error| panic!("{}: reference: {error}", case.name));
        let extent = case.plan.extent;
        let surface = match surfaces.get(&(extent.width, extent.height)) {
            Some(surface) => *surface,
            None => {
                let surface = gpu
                    .create_surface(SurfaceTarget::Offscreen(extent))
                    .expect("create an offscreen surface");
                surfaces.insert((extent.width, extent.height), surface);
                surface
            }
        };
        let rendered = match gpu
            .upload(case.uploads.clone())
            .and_then(|()| gpu.execute(&case.plan, &FrameInputs::new(surface)))
        {
            Ok(_) => gpu.read_pixels(surface).await,
            Err(error) => Err(error),
        };
        let actual = match rendered {
            Ok(actual) => actual,
            Err(error) => {
                failures.push(format!("{}: {error}", case.name));
                continue;
            }
        };
        let comparison = compare(&case.plan, &reference, &actual, config.tolerance);
        compared += 1;
        console_log!(
            "{} {}: interior max {}, soft max {}, edge max {}",
            if comparison.passed() { "ok  " } else { "FAIL" },
            case.name,
            comparison.interior_max,
            comparison.soft_max,
            comparison.edge_max
        );
        if !comparison.passed() {
            failures.push(format!(
                "{}: {} samples over tolerance, first {:?}",
                case.name,
                comparison.failing_samples,
                comparison.failures.first()
            ));
        }
    }
    console_log!("compared {compared} cases, {} failures", failures.len());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
