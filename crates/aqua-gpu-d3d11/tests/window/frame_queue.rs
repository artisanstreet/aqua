use aqua_core::Oklch;
use aqua_gpu_d3d11::hal::selection::AdapterPreference;
use aqua_gpu_d3d11::window::MAX_FRAMES_IN_FLIGHT;
use aqua_graph::{plan_paint, BackdropBlur, Extent, FramePlan, PaintCommand, Quad};
use aqua_protocol::{FrameInputs, GpuBackend, PresentHint};

use crate::backend::{backend, open};
use crate::test_window::TestWindow;

const FRAMES: usize = 60;
const BLURS: usize = 12;

fn slower_than_the_display(extent: Extent) -> FramePlan {
    let commands: Vec<PaintCommand> = (0..BLURS)
        .flat_map(|_| {
            [
                PaintCommand::Quad(Quad {
                    bounds: extent.bounds(),
                    radius: 0.0,
                    border_width: 0.0,
                    fill: Oklch::from_hex("#3b82f6").unwrap().with_alpha(0.1),
                    border_color: Oklch::TRANSPARENT,
                }),
                PaintCommand::BackdropBlur(BackdropBlur {
                    bounds: extent.bounds(),
                    radius: 8.0,
                    corner_radius: 0.0,
                    mask: None,
                }),
            ]
        })
        .collect();
    plan_paint(extent, Oklch::from_hex("#101010").unwrap(), &commands).unwrap()
}

#[test]
fn frames_do_not_pile_up_when_drawing_is_slower_than_the_display() {
    let mut backend = backend(AdapterPreference::Warp);
    let window = TestWindow::open(1280, 800);
    let (surface, extent) = open(&mut backend, &window);
    let plan = slower_than_the_display(extent);
    let deepest = (0..FRAMES)
        .map(|_| {
            backend.wait_for_frame_slot(surface).unwrap();
            backend.execute(&plan, &FrameInputs::new(surface)).unwrap();
            backend.present(surface, PresentHint::Vsync).unwrap();
            window.pump();
            backend.frames_in_flight(surface).unwrap()
        })
        .max()
        .unwrap();
    assert_eq!(
        deepest, MAX_FRAMES_IN_FLIGHT,
        "the display shows input from this many frames ago"
    );
}
