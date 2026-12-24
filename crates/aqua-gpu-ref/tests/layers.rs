use aqua_core::{Oklch, Rect};
use aqua_gpu_ref::conformance::assets::{
    standard_uploads, ATLAS, ATLAS_EXTENT, PHOTO, PHOTO_EXTENT,
};
use aqua_gpu_ref::conformance::cases::quad;
use aqua_gpu_ref::frame::Frame;
use aqua_gpu_ref::kernels::{Kernels, INVERT};
use aqua_gpu_ref::raster::to_rgba8;
use aqua_gpu_ref::RefBackend;
use aqua_graph::{
    plan_paint, BackdropBlur, BlurMask, ColorMatrix, CustomPassSpec, Extent, FramePlan, Image,
    PaintCommand, TextureRef,
};
use aqua_protocol::{
    FrameInputs, FrameReport, GpuBackend, GpuReadback, SurfacePixels, SurfaceTarget, TextureOp,
    TextureRegion, TextureUpload, UploadBatch,
};

const EXTENT: Extent = Extent::new(48, 36);

fn render(
    backend: &mut RefBackend,
    inputs: FrameInputs,
    plan: &FramePlan,
) -> (FrameReport, SurfacePixels) {
    let report = backend.execute(plan, &inputs).unwrap();
    let pixels = backend.read_surface(inputs.surface).unwrap();
    let expected = Frame::new(plan, backend.textures(), &Kernels::standard())
        .run()
        .unwrap();
    assert_eq!(pixels.rgba8, to_rgba8(&expected));
    (report, pixels)
}

fn layers(opacity: f32, saturation: f32, invert: f32) -> FramePlan {
    let bounds = EXTENT.bounds();
    plan_paint(
        EXTENT,
        Oklch::TRANSPARENT,
        &[
            PaintCommand::PushOpacity(opacity),
            quad(0.0, 0.0, 48.0, 36.0, "#94b7ec", 1.0, 4.0, 1.0),
            PaintCommand::PushRoundedClip {
                rect: bounds,
                radius: 8.0,
            },
            PaintCommand::PushMask {
                bounds,
                tiles: vec![BlurMask {
                    bounds,
                    texels: ATLAS_EXTENT.bounds(),
                    source: ATLAS,
                }],
            },
            PaintCommand::PushCustomEffect {
                bounds,
                spec: CustomPassSpec {
                    isolate_backdrop: false,
                    reference: None,
                    name: INVERT.into(),
                    hlsl: String::new(),
                    entry: "main".into(),
                    compiled: None,
                    bounds,
                    params: vec![invert],
                },
            },
            PaintCommand::PushColorMatrix {
                bounds,
                matrix: ColorMatrix::saturation(saturation),
            },
            PaintCommand::Image(Image {
                source: PHOTO,
                bounds,
                texels: PHOTO_EXTENT.bounds(),
                radius: 0.0,
            }),
            PaintCommand::PopColorMatrix,
            PaintCommand::PopCustomEffect,
            PaintCommand::PopClip,
            PaintCommand::PopClip,
            PaintCommand::PopOpacity,
        ],
    )
    .unwrap()
}

#[test]
fn changing_group_opacity_reuses_content_and_changed_effects_redraw_their_consumers() {
    let mut backend = RefBackend::new();
    backend.upload(standard_uploads()).unwrap();
    let inputs = FrameInputs::new(
        backend
            .create_surface(SurfaceTarget::Offscreen(EXTENT))
            .unwrap(),
    );
    let (cold, first) = render(&mut backend, inputs, &layers(0.7, 0.3, 1.0));
    let (warm, faded) = render(&mut backend, inputs, &layers(0.3, 0.3, 1.0));
    assert_ne!(first, faded);
    assert_eq!(warm.passes, 1);
    assert!(warm.instances < cold.instances);
    let (shader, normal) = render(&mut backend, inputs, &layers(0.3, 0.3, 0.0));
    assert_ne!(normal, faded);
    assert!(shader.passes > warm.passes && shader.passes < cold.passes);
    let (matrix, colorful) = render(&mut backend, inputs, &layers(0.3, 1.0, 0.0));
    assert_ne!(normal, colorful);
    assert!(matrix.passes > shader.passes && matrix.passes < cold.passes);
}

#[test]
fn changing_mask_only_redraws_consumers_and_replacing_image_regenerates_the_entire_chain() {
    let mut backend = RefBackend::new();
    backend.upload(standard_uploads()).unwrap();
    let inputs = FrameInputs::new(
        backend
            .create_surface(SurfaceTarget::Offscreen(EXTENT))
            .unwrap(),
    );
    let plan = layers(0.7, 0.3, 0.9);
    let (cold, masked) = render(&mut backend, inputs, &plan);
    let replace = |handle, extent, data| UploadBatch {
        textures: vec![TextureUpload {
            handle,
            op: TextureOp::Write {
                region: TextureRegion { x: 0, y: 0, extent },
                data,
            },
        }],
    };
    backend
        .upload(replace(
            ATLAS,
            ATLAS_EXTENT,
            vec![255; ATLAS_EXTENT.texels() as usize],
        ))
        .unwrap();
    let (mask, unmasked) = render(&mut backend, inputs, &plan);
    assert_ne!(masked, unmasked);
    assert!(mask.passes > 1 && mask.passes < cold.passes);
    backend
        .upload(replace(
            PHOTO,
            PHOTO_EXTENT,
            vec![255; PHOTO_EXTENT.texels() as usize * 4],
        ))
        .unwrap();
    let (image, replaced) = render(&mut backend, inputs, &plan);
    assert_ne!(unmasked, replaced);
    assert_eq!(image.passes, cold.passes);
    backend.recover().unwrap();
    let (restored, reloaded) = render(&mut backend, inputs, &plan);
    assert_eq!(restored.passes, cold.passes);
    assert_eq!(reloaded, replaced);
}

#[test]
fn a_backdrop_inside_a_rounded_layer_samples_the_current_surface() {
    let mut backend = RefBackend::new();
    let inputs = FrameInputs::new(
        backend
            .create_surface(SurfaceTarget::Offscreen(EXTENT))
            .unwrap(),
    );
    let bounds = Rect::from_edges(3.0, 2.0, 45.0, 34.0);
    let frame = |color| {
        plan_paint(
            EXTENT,
            Oklch::TRANSPARENT,
            &[
                quad(0.0, 0.0, 48.0, 36.0, color, 1.0, 0.0, 0.0),
                PaintCommand::PushRoundedClip {
                    rect: bounds,
                    radius: 7.0,
                },
                PaintCommand::BackdropBlur(BackdropBlur {
                    bounds,
                    radius: 4.0,
                    corner_radius: 0.0,
                    mask: None,
                }),
                PaintCommand::PopClip,
            ],
        )
        .unwrap()
    };
    let red = frame("#ef3659");
    assert!(red
        .passes
        .iter()
        .any(|pass| pass.reads.contains(&TextureRef::Surface)));
    let (cold, first) = render(&mut backend, inputs, &red);
    let (changed, second) = render(&mut backend, inputs, &frame("#429af5"));
    assert_ne!(first, second);
    assert_eq!(cold.passes, changed.passes);
}
