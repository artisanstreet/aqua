#![cfg(target_os = "linux")]

mod support;

use aqua_core::Oklch;
use aqua_gpu_ref::conformance::assets::{standard_uploads, PHOTO, PHOTO_EXTENT};
use aqua_gpu_vulkan::hal::budget::Trim;
use aqua_gpu_vulkan::scene::{AdapterPreference, SurfaceFormat};
use aqua_graph::{plan_paint, ColorMatrix, Extent, Image, PaintCommand};
use aqua_protocol::{
    FrameInputs, GpuBackend, GpuReadback, SurfaceTarget, TextureOp, TextureRegion, TextureUpload,
    UploadBatch,
};

#[test]
fn reuses_resident_effects_until_upload_or_trim() {
    let Some(mut backend) = support::open(AdapterPreference::Software, SurfaceFormat::Rgba16Float)
    else {
        return;
    };
    let extent = Extent::new(64, 48);
    let bounds = extent.bounds();
    backend.upload(standard_uploads()).unwrap();
    let surface = backend
        .create_surface(SurfaceTarget::Offscreen(extent))
        .unwrap();
    let inputs = FrameInputs::new(surface);
    let plan = plan_paint(
        extent,
        Oklch::TRANSPARENT,
        &[
            PaintCommand::PushColorMatrix {
                bounds,
                matrix: ColorMatrix::saturation(0.6),
            },
            PaintCommand::Image(Image {
                source: PHOTO,
                bounds,
                texels: PHOTO_EXTENT.bounds(),
                radius: 0.0,
            }),
            PaintCommand::PopColorMatrix,
        ],
    )
    .unwrap();
    let cold = backend.execute(&plan, &inputs).unwrap();
    let original = backend.read_surface(surface).unwrap();
    let warm = backend.execute(&plan, &inputs).unwrap();
    assert_eq!(warm.passes, 1);
    assert!(warm.instances < cold.instances);
    assert_eq!(backend.read_surface(surface).unwrap(), original);
    backend
        .upload(UploadBatch {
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
    assert_eq!(backend.execute(&plan, &inputs).unwrap().passes, cold.passes);
    let updated = backend.read_surface(surface).unwrap();
    assert_ne!(updated, original);
    backend.trim(&Trim {
        free_transients: true,
        ..Trim::default()
    });
    assert_eq!(backend.execute(&plan, &inputs).unwrap().passes, cold.passes);
    assert_eq!(backend.read_surface(surface).unwrap(), updated);
    support::assert_clean(&backend);
}

#[test]
fn identical_sized_opacity_groups_retain_separate_pixels_when_the_budget_allows() {
    use aqua_gpu_ref::conformance::cases::quad;
    use aqua_gpu_vulkan::scene::{Descriptors, OffscreenOptions, SceneOptions};
    let extent = Extent::new(72, 32);
    let mut commands = Vec::new();
    for (x, color) in [(0.0, "#bb1038"), (40.0, "#11aacf")] {
        commands.extend([
            PaintCommand::PushOpacity(0.5),
            quad(x, 0.0, 32.0, 32.0, color, 1.0, 6.0, 0.0),
            quad(x + 8.0, 8.0, 16.0, 16.0, "#eeeeff", 1.0, 0.0, 0.0),
            PaintCommand::PopOpacity,
        ]);
    }
    let plan = plan_paint(extent, Oklch::TRANSPARENT, &commands).unwrap();
    let bytes = Extent::new(32, 32).texels() * 8;
    let mut expected = None;
    for ceiling in [bytes, 2 * bytes] {
        let Some(mut backend) = support::open_with(OffscreenOptions {
            device: support::options(AdapterPreference::Software, Descriptors::Automatic),
            scene: SceneOptions {
                transient_ceiling: Some(ceiling),
                ..SceneOptions::default()
            },
            ..OffscreenOptions::default()
        }) else {
            return;
        };
        let surface = backend
            .create_surface(SurfaceTarget::Offscreen(extent))
            .unwrap();
        let cold = backend.execute(&plan, &FrameInputs::new(surface)).unwrap();
        let pixels = backend.read_surface(surface).unwrap();
        let warm = backend.execute(&plan, &FrameInputs::new(surface)).unwrap();
        assert_eq!(backend.read_surface(surface).unwrap(), pixels);
        assert!(backend.transient_bytes() <= ceiling);
        match expected {
            None => {
                assert_eq!(warm.passes, cold.passes);
                let nested = plan_paint(
                    extent,
                    Oklch::TRANSPARENT,
                    &[
                        PaintCommand::PushOpacity(0.5),
                        quad(0.0, 0.0, 32.0, 32.0, "#bb1038", 1.0, 6.0, 0.0),
                        PaintCommand::PushOpacity(0.5),
                        quad(0.0, 0.0, 32.0, 32.0, "#11aacf", 1.0, 6.0, 0.0),
                        quad(8.0, 8.0, 16.0, 16.0, "#eeeeff", 1.0, 0.0, 0.0),
                        PaintCommand::PopOpacity,
                        PaintCommand::PopOpacity,
                    ],
                )
                .unwrap();
                assert!(backend
                    .execute(&nested, &FrameInputs::new(surface))
                    .is_err());
                backend.execute(&plan, &FrameInputs::new(surface)).unwrap();
                assert_eq!(backend.read_surface(surface).unwrap(), pixels);
                expected = Some(pixels);
            }
            Some(ref baseline) => {
                assert_eq!(&pixels, baseline);
                assert_eq!(warm.passes + 2, cold.passes);
            }
        }
        support::assert_clean(&backend);
    }
}
