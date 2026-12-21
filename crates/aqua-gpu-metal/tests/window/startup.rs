use aqua_gpu_metal::window::{Alpha, WindowBackend, WindowOptions};
use aqua_protocol::GpuBackend;
use aqua_protocol::PresentHint;

use super::support::{self, extent_of, painted, srgb, surface_on};

pub fn early_start_warms_the_rest_after_the_first_frame() {
    if !support::appkit() || !support::usable() {
        return;
    }
    let window = support::window("metal early start", (200.0, 120.0), (40, 80));
    let plan = painted(extent_of(window), srgb(24, 26, 30), &[]);
    WindowBackend::begin_early(WindowOptions::from_env(), || None);
    let mut backend = WindowBackend::take_early()
        .expect("the early backend was started")
        .expect("the early backend opens the device");
    assert!(WindowBackend::take_early().is_none());
    let surface = surface_on(&mut backend, window, Alpha::Opaque);
    support::frame(&mut backend, surface, &plan, PresentHint::Vsync);
    assert!(
        !backend.startup_pending(),
        "nothing else warms before a frame shows"
    );
    let before = backend.pipeline_stats();

    backend.finish_startup();
    let steps = std::iter::from_fn(|| {
        backend
            .startup_pending()
            .then(|| backend.startup_step().expect("a pipeline warms"))
    })
    .count();

    let after = backend.pipeline_stats();
    assert!(steps > 0);
    assert_eq!(
        (after.compiled + after.loaded) as usize,
        (before.compiled + before.loaded) as usize + steps
    );
    assert_eq!(after.late, 0);
    backend.destroy_surface(surface).expect("a live surface");
}
