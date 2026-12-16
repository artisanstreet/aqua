use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use aqua::render::damage::{DamagePlanner, LastLowering};
use aqua::render::lower::Lowering;
use aqua_core::geometry::{CornerRadii, Insets, Rect};
use aqua_core::scene::{DisplayItem, TextRun};
use aqua_core::shape::{ShapeProgram, ShapeTransition};
use aqua_core::{NodeId, Oklch, Size};
use aqua_scene::Scene;
use aqua_text::{SharedFonts, SharedRuns};
use aqua_transport::Lowering as _;

const VIEWPORT: Size = Size {
    w: 1518.0,
    h: 900.0,
};
const SCALE: f32 = 1.25;

fn color(r: u8, g: u8, b: u8, a: f32) -> Oklch {
    Oklch::from_srgb8(r, g, b, a)
}

fn rect_item(x: f32, y: f32, fill: Oklch) -> DisplayItem {
    DisplayItem::Rect {
        bounds: Rect {
            x,
            y,
            w: 48.0,
            h: 20.0,
        },
        radius: 4.0,
        fill,
        border_width: 0.0,
        border_color: Oklch::TRANSPARENT,
        shadow: None,
    }
}

fn text_item(x: f32, y: f32, id: u64, revision: u64, color: Oklch) -> DisplayItem {
    DisplayItem::Text {
        gradient: None,
        at: [x, y],
        run: TextRun { id, revision },
        color,
        opacity: 1.0,
    }
}

static PAINT_CALLS: AtomicUsize = AtomicUsize::new(0);

fn paint_shape(bounds: Rect, target: Rect, _params: &[f32]) -> Vec<DisplayItem> {
    PAINT_CALLS.fetch_add(1, Ordering::Relaxed);
    vec![DisplayItem::Quad {
        bounds: Rect {
            x: bounds.x + (target.x - bounds.x) * 0.5,
            y: bounds.y,
            w: bounds.w,
            h: bounds.h,
        },
        corners: CornerRadii::uniform(6.0),
        fill: color(80, 120, 200, 1.0),
        border_widths: Insets::uniform(1.0),
        border_color: color(120, 160, 240, 0.8),
        dashed: false,
    }]
}

fn shape_item(x: f32, y: f32, dx: f32) -> DisplayItem {
    let bounds = Rect {
        x,
        y,
        w: 60.0,
        h: 24.0,
    };
    let target = Rect {
        x: x + dx,
        y,
        w: 60.0,
        h: 24.0,
    };
    DisplayItem::Shape {
        bounds,
        damage: bounds.union(target),
        program: Arc::new(ShapeProgram {
            name: "perf.shape".into(),
            parameters: Arc::from([]),
            paint: paint_shape,
        }),
        target,
        transition: ShapeTransition {
            duration: std::time::Duration::from_millis(200),
            easing: [0.0, 0.0, 1.0, 1.0],
            vertical_reveal: false,
        },
    }
}

struct BenchScene {
    scene: Scene,
    fonts: SharedFonts,
    runs: SharedRuns,
    rect_node: NodeId,
    text_node: NodeId,
    text_run_id: u64,
    shape_node: NodeId,
}

fn build_scene(total_nodes: usize) -> BenchScene {
    let fonts = SharedFonts::new();
    let runs = SharedRuns::new();
    let mut scene = Scene::new();
    let mut rect_node = None;
    let mut text_node = None;
    let mut text_run_id = 0u64;
    let mut shape_node = None;

    for i in 0..total_nodes {
        let col = (i % 20) as f32;
        let row = (i / 20) as f32;
        let x = 16.0 + col * 72.0;
        let y = 16.0 + (row % 30.0) * 28.0;
        match i % 10 {
            0 => {
                let id = scene.insert(shape_item(x, y, 0.0));
                if i == total_nodes / 2 - (total_nodes / 2) % 10 {
                    shape_node = Some(id);
                }
            }
            1..=3 => {
                let run_id = (i as u64) + 1;
                let id = scene.insert(text_item(x, y, run_id, 1, color(220, 220, 230, 1.0)));
                if text_node.is_none() && i >= total_nodes / 2 {
                    text_node = Some(id);
                    text_run_id = run_id;
                }
            }
            _ => {
                let id = scene.insert(rect_item(x, y, color(40, 44, 52, 1.0)));
                if rect_node.is_none() && i >= total_nodes / 2 {
                    rect_node = Some(id);
                }
            }
        }
    }

    BenchScene {
        scene,
        fonts,
        runs,
        rect_node: rect_node.expect("rect node"),
        text_node: text_node.expect("text node"),
        text_run_id,
        shape_node: shape_node.expect("shape node"),
    }
}

fn percentile(sorted: &[f64], at: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * at) as usize]
}

fn measure_kind(size: usize, label: &str, mut edit: impl FnMut(&mut BenchScene, usize)) {
    let mut bench = build_scene(size);
    let mut lowering = Lowering::new(bench.fonts.clone(), bench.runs.clone());
    lowering.lift_pulses(true);
    let mut planner = DamagePlanner::new();

    // Warm up / establish committed baseline.
    let lifted = lowering.lifted_pulses(&bench.scene);
    planner.plan(
        &bench.scene,
        &bench.runs,
        VIEWPORT,
        SCALE,
        LastLowering {
            lifted: &lifted,
            ..LastLowering::SETTLED
        },
    );
    planner.commit();

    let warmup = 20usize;
    let iters = 120usize;
    let mut samples_us = Vec::with_capacity(iters);
    let mut paint_calls_total = 0usize;

    for step in 0..(warmup + iters) {
        edit(&mut bench, step);
        let before_paints = PAINT_CALLS.load(Ordering::Relaxed);
        let started = Instant::now();
        let lifted = lowering.lifted_pulses(&bench.scene);
        let _plan = planner.plan(
            &bench.scene,
            &bench.runs,
            VIEWPORT,
            SCALE,
            LastLowering {
                lifted: &lifted,
                ..LastLowering::SETTLED
            },
        );
        let elapsed_us = started.elapsed().as_secs_f64() * 1e6;
        planner.commit();
        let paints = PAINT_CALLS.load(Ordering::Relaxed) - before_paints;
        if step >= warmup {
            samples_us.push(elapsed_us);
            paint_calls_total += paints;
        }
    }

    samples_us.sort_by(f64::total_cmp);
    let p50 = percentile(&samples_us, 0.50);
    let p95 = percentile(&samples_us, 0.95);
    let mean = samples_us.iter().sum::<f64>() / samples_us.len() as f64;
    let paints_per_frame = paint_calls_total as f64 / iters as f64;
    println!(
        "perf-damage nodes={size:>5} edit={label:<5} p50_us={p50:>7.1} p95_us={p95:>7.1} damage_us={mean:>7.1} paints_per_frame={paints_per_frame:.1}"
    );
}

#[test]
#[ignore]
fn single_node_edit_scaling() {
    for &nodes in &[500usize, 2_000, 10_000] {
        measure_kind(nodes, "rect", |bench, step| {
            let shade = (step % 200) as u8;
            bench
                .scene
                .update_fill(bench.rect_node, color(shade, 80, 140, 1.0));
        });
        measure_kind(nodes, "text", |bench, step| {
            let dx = (step % 10) as f32;
            bench.scene.update(
                bench.text_node,
                text_item(
                    100.0 + dx,
                    120.0,
                    bench.text_run_id,
                    (step as u64) + 2,
                    color(230, 230, 240, 1.0),
                ),
            );
        });
        measure_kind(nodes, "shape", |bench, step| {
            let target = ((step % 100) as f32) / 100.0;
            bench
                .scene
                .update(bench.shape_node, shape_item(140.0, 160.0, target));
        });
    }
}
