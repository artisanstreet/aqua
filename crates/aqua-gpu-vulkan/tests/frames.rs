#![cfg(target_os = "linux")]

mod support;

use aqua_core::Oklch;
use aqua_gpu_vulkan::scene::{
    AdapterPreference, Descriptors, OffscreenBackend, OffscreenOptions, SceneOptions, SurfaceFormat,
};
use aqua_graph::{plan_paint, Extent};
use aqua_protocol::{FrameInputs, GpuBackend, SurfaceTarget};

fn timed(scene: SceneOptions) -> Option<(bool, bool)> {
    let mut backend: OffscreenBackend = support::open_with(OffscreenOptions {
        device: support::options(AdapterPreference::Software, Descriptors::Automatic),
        format: SurfaceFormat::Bgra8Unorm,
        scene,
        ..OffscreenOptions::default()
    })?;
    let extent = Extent::new(64, 48);
    let surface = backend
        .create_surface(SurfaceTarget::Offscreen(extent))
        .expect("surface");
    let plan = plan_paint(extent, Oklch::from_srgb8(20, 90, 160, 1.0), &[]).expect("plan");
    let reports: Vec<_> = (0..4)
        .map(|_| {
            backend
                .execute(&plan, &FrameInputs::new(surface))
                .expect("execute")
        })
        .collect();
    Some((
        reports.iter().any(|report| report.gpu_time.is_some()),
        !backend.gpu_pass_times().is_empty(),
    ))
}

#[test]
fn gpu_timestamps_are_only_written_when_profiling_asks_for_them() {
    let Some(default) = timed(SceneOptions::default()) else {
        return;
    };
    assert_eq!(default, (false, false), "no timestamp queries by default");
    let requested = timed(SceneOptions {
        timestamps: true,
        ..SceneOptions::default()
    })
    .expect("the same adapter opens twice");
    assert_eq!(
        requested,
        (true, true),
        "requested timestamps time every pass"
    );
}
