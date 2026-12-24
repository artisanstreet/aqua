#![cfg(target_os = "linux")]

mod support;

use aqua_core::Oklch;
use aqua_gpu_ref::conformance::render;
use aqua_gpu_ref::RefBackend;
use aqua_gpu_vulkan::scene::{AdapterPreference, SurfaceFormat};
use aqua_graph::{plan_paint, Extent, PaintCommand, Shadow, ShadowCast};

#[test]
fn inner_corner_coverage_matches_reference_even_when_the_hole_leaves_the_box() {
    let Some(mut gpu) = support::open(AdapterPreference::Software, SurfaceFormat::Rgba16Float)
    else {
        return;
    };
    let mut reference = RefBackend::new();
    let bounds = Extent::new(56, 40).bounds().translate(8.0, 8.0);
    for (sigma, offset) in [(0.0, [4.0, 4.0]), (3.0, [4.0, 4.0]), (3.0, [0.0, 60.0])] {
        let plan = plan_paint(
            Extent::new(72, 56),
            Oklch::TRANSPARENT,
            &[
                PaintCommand::PushRoundedClip {
                    rect: bounds,
                    radius: 14.0,
                },
                PaintCommand::Shadow(Shadow {
                    bounds,
                    radius: 14.0,
                    offset,
                    sigma,
                    spread: -2.0,
                    color: Oklch::BLACK.with_alpha(0.5),
                    cast: ShadowCast::Inset,
                }),
                PaintCommand::PopClip,
            ],
        )
        .unwrap();
        let expected = render(&mut reference, &plan).unwrap();
        let actual = render(&mut gpu, &plan).unwrap();
        for (index, (a, b)) in expected
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .zip(actual.rgba8.as_chunks::<4>().0)
            .enumerate()
        {
            assert!(
                a[3].abs_diff(b[3]) < 9,
                "pixel {index} at {sigma} and {offset:?} expected {a:?}, got {b:?}"
            );
        }
    }
    support::assert_clean(&gpu);
}
