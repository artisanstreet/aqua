#![cfg(target_vendor = "apple")]

mod support;

use std::time::Duration;

use aqua_core::geometry::Rect;
use aqua_core::Oklch;
use aqua_gpu_metal::scene::{
    OffscreenBackend, OffscreenOptions, PassTiming, SceneOptions, SurfaceFormat,
};
use aqua_gpu_ref::conformance::cases;
use aqua_graph::{plan_paint, Extent, PaintCommand, Quad};
use aqua_protocol::{FrameInputs, GpuBackend, GpuReadback, SurfaceTarget};

fn backend(timestamps: bool) -> Option<OffscreenBackend> {
    support::open_with(OffscreenOptions {
        format: SurfaceFormat::Bgra8Unorm,
        scene: SceneOptions {
            timestamps,
            ..SceneOptions::default()
        },
        ..OffscreenOptions::default()
    })
}

fn render_case(backend: &mut OffscreenBackend, name: &str) {
    let case = cases()
        .into_iter()
        .find(|case| case.name == name)
        .expect("a conformance case");
    let surface = backend
        .create_surface(SurfaceTarget::Offscreen(case.plan.extent))
        .expect("surface");
    backend.upload(case.uploads.clone()).expect("upload");
    for _ in 0..3 {
        backend
            .execute(&case.plan, &FrameInputs::new(surface))
            .expect("execute");
        backend.read_surface(surface).expect("readback");
    }
}

fn measured(backend: &OffscreenBackend) -> Option<Vec<(&'static str, Duration)>> {
    match backend.gpu_pass_timing() {
        PassTiming::Measured { passes, unmeasured } => {
            assert_eq!(*unmeasured, 0, "every pass is measured: {passes:?}");
            Some(
                passes
                    .iter()
                    .map(|pass| (pass.label, pass.duration))
                    .collect(),
            )
        }
        PassTiming::Unsupported(reason) => {
            eprintln!("SKIP-NO-PASS-TIMESTAMPS: {reason}");
            None
        }
        PassTiming::Off => panic!("timing was asked for"),
    }
}

#[test]
fn each_encoder_of_a_frame_reports_its_own_gpu_time() {
    let Some(mut backend) = backend(true) else {
        return;
    };
    render_case(&mut backend, "explicit_clear_before_backdrop_read");
    let Some(passes) = measured(&backend) else {
        return;
    };
    let total = backend.gpu_time().expect("a finished frame has a GPU time");
    assert!(
        passes.len() > 1,
        "a backdrop read splits the frame: {passes:?}"
    );
    assert!(passes.iter().all(|(_, time)| *time > Duration::ZERO));
    let longest = passes.iter().map(|(_, time)| *time).max();
    assert!(
        longest <= Some(total * 2),
        "no pass outlasts its frame: {passes:?} in {total:?}"
    );
    support::assert_clean(&backend);
}

#[test]
fn a_heavier_pass_reports_a_longer_time() {
    let Some(mut backend) = backend(true) else {
        return;
    };
    let extent = Extent {
        width: 2048,
        height: 2048,
    };
    let surface = backend
        .create_surface(SurfaceTarget::Offscreen(extent))
        .expect("surface");
    let mut time = |layers: usize| {
        let quads: Vec<PaintCommand> = (0..layers)
            .map(|_| {
                PaintCommand::Quad(Quad {
                    bounds: Rect {
                        x: 0.0,
                        y: 0.0,
                        w: 2048.0,
                        h: 2048.0,
                    },
                    radius: 8.0,
                    border_width: 0.0,
                    fill: Oklch::from_srgb8(200, 40, 40, 0.5),
                    border_color: Oklch::TRANSPARENT,
                })
            })
            .collect();
        let plan = plan_paint(extent, Oklch::TRANSPARENT, &quads).expect("a plan");
        for _ in 0..6 {
            backend
                .execute(&plan, &FrameInputs::new(surface))
                .expect("execute");
            backend.read_surface(surface).expect("readback");
        }
        measured(&backend).map(|passes| passes.iter().map(|(_, time)| *time).sum::<Duration>())
    };
    let (Some(light), Some(heavy)) = (time(1), time(64)) else {
        return;
    };
    assert!(
        heavy > light * 4,
        "64 layers of blending take longer than one: {heavy:?} against {light:?}"
    );
}

#[test]
fn a_backend_without_timestamps_says_so() {
    let Some(mut backend) = backend(false) else {
        return;
    };
    render_case(&mut backend, "explicit_clear_before_backdrop_read");
    assert_eq!(*backend.gpu_pass_timing(), PassTiming::Off);
}
