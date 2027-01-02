#![cfg(target_arch = "wasm32")]

use std::collections::HashMap;

use aqua_core::{geometry::Rect, shader::CompiledShader, Oklch};
use aqua_gpu_ref::conformance::{
    all_cases, compare, requirements, Case, Requirement, Session, SuiteConfig, Tolerance,
};
use aqua_gpu_ref::kernels::INVERT;
use aqua_gpu_ref::RefBackend;
use aqua_gpu_webgpu::{Blending, WebGpu};
use aqua_graph::{
    Blend, CustomPassSpec, Extent, ImageInstance, Linear2, Pass, PassKind, PlanLimits,
    QuadInstance, RenderGraph, ShaderId, TextureFormat, TextureRef,
};
use aqua_protocol::{FrameInputs, GpuBackend, PresentHint, SurfaceTarget, UploadBatch};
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
            spec.compiled = Some(invert_shader());
        }
    }
    case
}

fn invert_shader() -> CompiledShader {
    CompiledShader {
        entry: "invert",
        dxbc: &[],
        spirv: &[],
        msl: "",
        wgsl: INVERT_WGSL,
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

fn quad(bounds: Rect, fill: Oklch) -> QuadInstance {
    QuadInstance {
        bounds,
        radius: 0.0,
        border_width: 0.0,
        fill,
        border_color: Oklch::TRANSPARENT,
        clip: None,
        gradient: None,
        opacity: 1.0,
        linear: Linear2::IDENTITY,
    }
}

fn hex(value: &str, alpha: f32) -> Oklch {
    Oklch::from_hex(value)
        .expect("a valid hex colour")
        .with_alpha(alpha)
}

fn custom_pass_over_drawn_content() -> Case {
    let extent = Extent::new(96, 72);
    let mut graph = RenderGraph::new(extent, hex("#101820", 1.0));
    let canvas = graph.create(extent, TextureFormat::Rgba16Float);
    let source = graph.create(extent, TextureFormat::Rgba16Float);
    graph.push(Pass::new(
        PassKind::Instanced {
            shader: ShaderId::Quad,
            instances: (0..6)
                .map(|stripe| {
                    quad(
                        rect(stripe as f32 * 16.0, 0.0, 8.0, 72.0),
                        hex("#ece030", 1.0),
                    )
                })
                .collect(),
        },
        Vec::new(),
        vec![canvas],
    ));
    graph.push(Pass::new(
        PassKind::Instanced {
            shader: ShaderId::Quad,
            instances: vec![
                quad(rect(12.0, 10.0, 40.0, 30.0), hex("#dd0030", 0.5)),
                quad(rect(40.0, 30.0, 44.0, 32.0), hex("#20c090", 1.0)),
            ],
        },
        Vec::new(),
        vec![source],
    ));
    graph.push(Pass::new(
        PassKind::Custom(CustomPassSpec {
            isolate_backdrop: false,
            reference: None,
            name: INVERT.into(),
            hlsl: String::new(),
            entry: "invert".into(),
            compiled: Some(invert_shader()),
            bounds: extent.bounds(),
            params: vec![1.0],
        }),
        vec![source],
        vec![canvas],
    ));
    graph.push(Pass::new(
        PassKind::Images {
            instances: vec![ImageInstance {
                source: canvas,
                bounds: extent.bounds(),
                texels: extent.bounds(),
                radius: 0.0,
                opacity: 1.0,
                clip: None,
                clip_radius: 0.0,
                blend: Blend::Over,
                linear: Linear2::IDENTITY,
                mask: None,
            }],
        },
        vec![canvas],
        vec![TextureRef::Surface],
    ));
    Case {
        name: "custom_pass_replaces_drawn_content".into(),
        plan: graph
            .plan(PlanLimits::default())
            .expect("the custom pass case plans"),
        uploads: UploadBatch::default(),
        scene: None,
    }
}

fn translucent_frame_with_a_hollow_center() -> Case {
    use aqua_core::vector::Brush;
    use aqua_graph::curve_paint::CurvePaint;
    use aqua_graph::slug::{pack_glyph, PathCommand::*, SlugGlyph, STORE_WIDTH};
    use aqua_graph::{SlugInstance, TextureHandle};
    use aqua_protocol::{TextureOp, TextureRegion, TextureUpload};

    let mut outline = SlugGlyph::from_path(&[
        Move([0.0, 0.0]),
        Line([1.0, 0.0]),
        Line([1.0, 0.75]),
        Line([0.0, 0.75]),
        Close,
        Move([0.02, 0.02]),
        Line([0.02, 0.73]),
        Line([0.98, 0.73]),
        Line([0.98, 0.02]),
        Close,
    ])
    .expect("the frame has two closed contours");
    outline.paint = Some(CurvePaint {
        brush: Brush::Solid(hex("#2078a8", 0.75)),
        from_em: aqua_core::Transform2D::IDENTITY,
    });
    let handle = TextureHandle(72);
    let extent = Extent::new(STORE_WIDTH, 2);
    let glyph = STORE_WIDTH - 12;
    let mut store = vec![[0.0; 4]; glyph as usize];
    store.extend(pack_glyph(&outline, glyph));
    store.resize((extent.width * extent.height) as usize, [0.0; 4]);
    let textures = [
        TextureOp::Create {
            extent,
            format: TextureFormat::Rgba32Float,
        },
        TextureOp::Write {
            region: TextureRegion { x: 0, y: 0, extent },
            data: bytemuck::cast_slice(&store).to_vec(),
        },
    ]
    .into_iter()
    .map(|op| TextureUpload { handle, op })
    .collect();
    let mut graph = RenderGraph::new(Extent::new(144, 112), hex("#ead6bd", 1.0));
    graph.draw_slug(
        TextureRef::Surface,
        handle,
        None,
        None,
        std::iter::once(SlugInstance {
            origin: [11.25, 5.75],
            linear: Linear2::scale(128.0, 128.0).then(Linear2::rotation(0.04)),
            glyph,
            em_bounds: outline.bounds,
            color: Oklch::WHITE,
            clip: Some(rect(6.5, 2.0, 130.0, 108.0)),
            opacity: 0.9,
        }),
    );
    Case {
        name: "translucent_frame_with_a_hollow_center".into(),
        plan: graph.plan(PlanLimits::default()).expect("the frame fits"),
        uploads: UploadBatch { textures },
        scene: None,
    }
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

#[derive(Clone, Copy, Debug)]
enum Target {
    Offscreen,
    Canvas,
}

#[wasm_bindgen_test]
async fn every_shared_case_matches_the_reference() {
    suite(Blending::DualSourceWhereAvailable, Target::Offscreen).await;
}

#[wasm_bindgen_test]
async fn every_shared_case_matches_the_reference_without_dual_source_blending() {
    suite(Blending::SingleSource, Target::Offscreen).await;
}

#[wasm_bindgen_test]
async fn every_shared_case_matches_the_reference_when_drawn_straight_into_the_canvas() {
    suite(Blending::DualSourceWhereAvailable, Target::Canvas).await;
}

async fn suite(blending: Blending, target: Target) {
    let mut gpu = WebGpu::with_blending(canvas(), blending)
        .await
        .expect("browser WebGPU");
    let capabilities = gpu.capabilities().clone();
    console_log!(
        "{blending:?} {target:?}: adapter {:?} on {}",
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
    let mut shown = None;
    let mut failures = Vec::new();
    let mut compared = 0;
    let cases = all_cases(&config).into_iter().map(translated).chain([
        custom_pass_over_drawn_content(),
        translucent_frame_with_a_hollow_center(),
    ]);
    for case in cases {
        if let Some(missing) = requirements(&case.plan)
            .into_iter()
            .find(|requirement| !requirement.offered_by(&capabilities.features))
        {
            if capabilities.backend == "WebGL2" && missing == Requirement::Compute {
                continue;
            }
            failures.push(format!("{}: not offered: {}", case.name, missing.name()));
            continue;
        }
        let reference = expected
            .render_case(&case)
            .unwrap_or_else(|error| panic!("{}: reference: {error}", case.name));
        let extent = case.plan.extent;
        let surface = match (target, shown) {
            (Target::Offscreen, _) => match surfaces.get(&(extent.width, extent.height)) {
                Some(surface) => *surface,
                None => {
                    let surface = gpu
                        .create_surface(SurfaceTarget::Offscreen(extent))
                        .expect("create an offscreen surface");
                    surfaces.insert((extent.width, extent.height), surface);
                    surface
                }
            },
            (Target::Canvas, None) => {
                let surface = gpu.attach_canvas(extent).expect("attach the canvas");
                shown = Some(surface);
                surface
            }
            (Target::Canvas, Some(surface)) => {
                gpu.resize_surface(surface, extent)
                    .expect("resize the canvas");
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
        if let Target::Canvas = target {
            gpu.present(surface, PresentHint::Vsync)
                .unwrap_or_else(|error| panic!("{}: present the canvas: {error}", case.name));
        }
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
    console_log!(
        "{blending:?} {target:?}: compared {compared} cases, {} failures",
        failures.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[wasm_bindgen_test]
async fn same_sized_layers_keep_their_own_pixels_until_the_shader_changes() {
    let mut gpu = WebGpu::with_blending(canvas(), Blending::SingleSource)
        .await
        .expect("browser WebGPU");
    let mut plan = custom_pass_over_drawn_content().plan;
    let surface = gpu
        .create_surface(SurfaceTarget::Offscreen(plan.extent))
        .unwrap();
    let inputs = FrameInputs::new(surface);
    let cold = gpu.execute(&plan, &inputs).unwrap();
    let first = gpu.read_pixels(surface).await.unwrap();
    for _ in 0..3 {
        let warm = gpu.execute(&plan, &inputs).unwrap();
        assert_eq!(warm.passes, 1);
        assert!(warm.instances < cold.instances);
        assert_eq!(gpu.read_pixels(surface).await.unwrap(), first);
    }
    let shader = plan
        .passes
        .iter_mut()
        .find_map(|pass| match &mut pass.kind {
            PassKind::Custom(spec) => Some(spec),
            _ => None,
        })
        .unwrap();
    shader.params[0] = 0.0;
    let changed = gpu.execute(&plan, &inputs).unwrap();
    assert!(changed.passes > 1 && changed.passes < cold.passes);
    let second = gpu.read_pixels(surface).await.unwrap();
    assert_ne!(second, first);
    gpu.release_idle();
    let reset = gpu.execute(&plan, &inputs).unwrap();
    assert_eq!(reset.passes, cold.passes);
    assert_eq!(gpu.read_pixels(surface).await.unwrap(), second);
}

#[wasm_bindgen_test]
async fn uploads_refresh_nested_layers_even_when_the_display_list_is_unchanged() {
    use aqua_gpu_ref::conformance::assets::{standard_uploads, PHOTO, PHOTO_EXTENT};
    use aqua_graph::{plan_paint, ColorMatrix, Image, PaintCommand};
    use aqua_protocol::{TextureOp, TextureRegion, TextureUpload};

    let mut gpu = WebGpu::with_blending(canvas(), Blending::SingleSource)
        .await
        .expect("browser WebGPU");
    gpu.upload(standard_uploads()).unwrap();
    let extent = Extent::new(72, 48);
    let bounds = extent.bounds();
    let plan = plan_paint(
        extent,
        Oklch::BLACK,
        &[
            PaintCommand::PushOpacity(0.8),
            PaintCommand::PushRoundedClip {
                rect: bounds,
                radius: 8.0,
            },
            PaintCommand::PushColorMatrix {
                bounds,
                matrix: ColorMatrix::saturation(0.45),
            },
            PaintCommand::Image(Image {
                source: PHOTO,
                bounds,
                texels: PHOTO_EXTENT.bounds(),
                radius: 0.0,
            }),
            PaintCommand::PopColorMatrix,
            PaintCommand::PopClip,
            PaintCommand::PopOpacity,
        ],
    )
    .unwrap();
    let surface = gpu
        .create_surface(SurfaceTarget::Offscreen(extent))
        .unwrap();
    let inputs = FrameInputs::new(surface);
    let cold = gpu.execute(&plan, &inputs).unwrap();
    let original = gpu.read_pixels(surface).await.unwrap();
    let warm = gpu.execute(&plan, &inputs).unwrap();
    assert_eq!(warm.passes, 1);
    assert!(cold.passes > warm.passes);
    assert_eq!(gpu.read_pixels(surface).await.unwrap(), original);
    gpu.upload(UploadBatch {
        textures: vec![TextureUpload {
            handle: PHOTO,
            op: TextureOp::Write {
                region: TextureRegion {
                    x: 0,
                    y: 0,
                    extent: PHOTO_EXTENT,
                },
                data: vec![255; PHOTO_EXTENT.texels() as usize * 4],
            },
        }],
    })
    .unwrap();
    let changed = gpu.execute(&plan, &inputs).unwrap();
    assert_eq!(changed.passes, cold.passes);
    let updated = gpu.read_pixels(surface).await.unwrap();
    assert_ne!(updated, original);
    gpu.release_idle();
    gpu.execute(&plan, &inputs).unwrap();
    assert_eq!(gpu.read_pixels(surface).await.unwrap(), updated);
}
