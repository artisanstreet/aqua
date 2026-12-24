use aqua_core::geometry::Rect;
use aqua_core::Oklch;
use std::time::Duration;

use aqua_gpu_metal::window::{Alpha, WindowBackend, WindowStats};
use aqua_graph::{Extent, FramePlan, PaintCommand, Shadow, ShadowCast};
use aqua_protocol::{FrameInputs, GpuBackend, GpuReadback, PresentHint, SurfaceId};

use super::support::{self, drive, extent_of, painted, quad, srgb, Flow, RenderThread, LIMIT};

const PATCH: Rect = Rect {
    x: 40.0,
    y: 36.0,
    w: 96.0,
    h: 80.0,
};
const STEPS: u32 = 6;

#[derive(Clone, Copy)]
enum Content {
    Whole,
    Culled,
}

fn scene(extent: Extent, clear: Oklch, step: u32, content: Content) -> FramePlan {
    let travel = (step % 4) as f32 * 9.0;
    let moving = [
        PaintCommand::PushOpacity(0.8),
        PaintCommand::Shadow(Shadow {
            bounds: Rect {
                x: 56.0 + travel,
                y: 52.0,
                w: 28.0,
                h: 28.0,
            },
            radius: 6.0,
            offset: [0.0, 2.0],
            sigma: 3.0,
            spread: 0.0,
            color: srgb(0, 0, 0).with_alpha(0.6),
            cast: ShadowCast::Whole,
        }),
        quad(
            Rect {
                x: 56.0 + travel,
                y: 52.0,
                w: 28.0,
                h: 28.0,
            },
            srgb(225, 29, 72),
            6.0,
        ),
        PaintCommand::PopOpacity,
    ];
    let straddling = quad(
        Rect {
            x: 120.0,
            y: 20.0,
            w: 70.0,
            h: 60.0,
        },
        Oklch::from_srgb8(34, 197, 94, 0.7),
        10.0,
    );
    let outside = match content {
        Content::Whole => quad(
            Rect {
                x: 8.0,
                y: 130.0,
                w: 150.0,
                h: 24.0,
            },
            srgb(59, 130, 246),
            0.0,
        ),
        Content::Culled => quad(
            Rect {
                x: 170.0,
                y: 110.0,
                w: 60.0,
                h: 40.0,
            },
            srgb(250, 204, 21),
            0.0,
        ),
    };
    let commands: Vec<PaintCommand> = [outside, straddling].into_iter().chain(moving).collect();
    painted(extent, clear, &commands)
}

struct Step {
    plan: FramePlan,
    damage: Option<Vec<Rect>>,
    expected: Vec<u8>,
    resize: Option<Extent>,
    bounds: Option<Rect>,
}

struct Drawn {
    bounds: Option<Rect>,
    pixels: Vec<u8>,
    stats: WindowStats,
}

fn attempt(backend: &mut WindowBackend, surface: SurfaceId, step: &Step) -> Option<Drawn> {
    if let Some(extent) = step.resize {
        backend
            .resize_surface(surface, extent)
            .expect("the surface resizes");
    }
    let bounds = backend.repaint_bounds(surface, &[PATCH]);
    backend
        .wait_for_frame_slot_with_hint(surface, PresentHint::Vsync)
        .expect("a frame slot");
    if backend.defer_unavailable_frame(surface) {
        return None;
    }
    let inputs = FrameInputs::new(surface);
    match &step.damage {
        Some(rects) => backend.execute_damaged(&step.plan, &inputs, rects),
        None => backend.execute(&step.plan, &inputs),
    }
    .expect("execute");
    let pixels = backend.read_surface(surface).expect("readback").rgba8;
    match &step.damage {
        Some(rects) => backend.present_with_damage(surface, PresentHint::Vsync, rects),
        None => backend.present(surface, PresentHint::Vsync),
    }
    .expect("present");
    Some(Drawn {
        bounds,
        pixels,
        stats: backend.stats(),
    })
}

fn differing(drawn: &[u8], wanted: &[u8]) -> usize {
    drawn
        .chunks(4)
        .zip(wanted.chunks(4))
        .filter(|(drawn, wanted)| drawn != wanted)
        .count()
}

fn whole(extent: Extent) -> Rect {
    Rect {
        x: 0.0,
        y: 0.0,
        w: extent.width as f32,
        h: extent.height as f32,
    }
}

fn steps(extent: Extent, clear: Oklch) -> Vec<Step> {
    let resized = Extent {
        width: extent.width - 8,
        height: extent.height - 6,
    };
    let first = scene(extent, clear, 0, Content::Whole);
    let partial = (1..=STEPS).map(|step| Step {
        plan: scene(extent, clear, step, Content::Culled),
        damage: Some(vec![PATCH]),
        expected: support::offscreen(&scene(extent, clear, step, Content::Whole)),
        resize: None,
        bounds: Some(PATCH),
    });
    let after_resize = scene(resized, clear, 0, Content::Whole);
    std::iter::once(Step {
        expected: support::offscreen(&first),
        plan: first,
        damage: None,
        resize: None,
        bounds: Some(whole(extent)),
    })
    .chain(partial)
    .chain(std::iter::once(Step {
        expected: support::offscreen(&after_resize),
        plan: after_resize,
        damage: Some(vec![PATCH]),
        resize: Some(resized),
        bounds: Some(whole(resized)),
    }))
    .collect()
}

fn partial_frames_match_full_repaints(alpha: Alpha, clear: Oklch, title: &str) {
    let Some(gpu) = RenderThread::start() else {
        return;
    };
    let window = support::window(title, (240.0, 160.0), (40, 80));
    let extent = extent_of(window);
    let surface = gpu.attach(window, alpha);
    let mut pending = std::collections::VecDeque::from(steps(extent, clear));
    let mut index = 0usize;
    drive(LIMIT, move |_, _| {
        let Some(step) = pending.pop_front() else {
            gpu.assert_clean();
            return Flow::Done;
        };
        let (step, drawn) = gpu.run(move |backend| {
            let drawn = attempt(backend, surface, &step);
            (step, drawn)
        });
        let Some(drawn) = drawn else {
            pending.push_front(step);
            return Flow::Wait(Duration::from_millis(2));
        };
        assert_eq!(drawn.bounds, step.bounds, "frame {index} repaint bounds");
        assert_eq!(
            differing(&drawn.pixels, &step.expected),
            0,
            "frame {index} equals the full repaint of the same scene"
        );
        let scissored = (index as u64).min(u64::from(STEPS));
        assert_eq!(drawn.stats.scissored_frames, scissored, "{:?}", drawn.stats);
        if step.damage.is_some() && step.resize.is_none() {
            assert_eq!(
                drawn.stats.last_repaint_area,
                (PATCH.w * PATCH.h) as i64,
                "{:?}",
                drawn.stats
            );
        }
        index += 1;
        Flow::Wait(Duration::ZERO)
    });
}

pub fn opaque_partial_frames() {
    if !support::appkit() {
        return;
    }
    partial_frames_match_full_repaints(Alpha::Opaque, srgb(32, 36, 44), "metal damage opaque");
}

pub fn premultiplied_partial_frames() {
    if !support::appkit() {
        return;
    }
    partial_frames_match_full_repaints(
        Alpha::Premultiplied,
        Oklch::from_srgb8(32, 36, 44, 0.55),
        "metal damage premultiplied",
    );
}
