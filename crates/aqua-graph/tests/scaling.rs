use std::time::Instant;

use aqua_core::{geometry::Rect, Oklch};
use aqua_graph::{
    plan_paint_with, validate, Barrier, Extent, Linear2, PaintCommand, Pass, PassKind, PlanLimits,
    Quad, QuadInstance, RenderGraph, ShaderId, TextureFormat, TextureRef,
};

const EXTENT: Extent = Extent {
    width: 1024,
    height: 1024,
};

fn paint_quad(x: f32, y: f32, w: f32, h: f32) -> PaintCommand {
    PaintCommand::Quad(Quad {
        bounds: Rect { x, y, w, h },
        radius: 0.0,
        border_width: 0.0,
        fill: Oklch::WHITE,
        border_color: Oklch::WHITE,
    })
}

fn quad_instance(x: f32, y: f32) -> QuadInstance {
    QuadInstance {
        bounds: Rect {
            x,
            y,
            w: 16.0,
            h: 16.0,
        },
        radius: 0.0,
        border_width: 0.0,
        fill: Oklch::WHITE,
        border_color: Oklch::WHITE,
        clip: None,
        gradient: None,
        opacity: 1.0,
        linear: Linear2::IDENTITY,
    }
}

fn composite(source: TextureRef) -> Pass {
    Pass::new(
        PassKind::Fullscreen {
            shader: ShaderId::LayerOver,
            opacity: 1.0,
        },
        vec![source],
        vec![TextureRef::Surface],
    )
}

fn flat_opacity_commands(layers: usize) -> Vec<PaintCommand> {
    let mut commands = Vec::with_capacity(layers * 4);
    for i in 0..layers {
        let x = ((i % 32) * 24) as f32;
        let y = (((i / 32) % 32) * 24) as f32;
        commands.push(PaintCommand::PushOpacity(0.5));
        commands.push(paint_quad(x, y, 20.0, 20.0));
        commands.push(paint_quad(x + 8.0, y + 8.0, 20.0, 20.0));
        commands.push(PaintCommand::PopOpacity);
    }
    commands
}

fn nested_opacity_commands(depth: usize) -> Vec<PaintCommand> {
    let mut commands = Vec::with_capacity(depth * 4);
    for i in 0..depth {
        let offset = (i % 64) as f32;
        commands.push(PaintCommand::PushOpacity(0.95));
        commands.push(paint_quad(offset, offset, 32.0, 32.0));
        commands.push(paint_quad(offset + 8.0, offset + 8.0, 32.0, 32.0));
    }
    for _ in 0..depth {
        commands.push(PaintCommand::PopOpacity);
    }
    commands
}

#[test]
fn flat_opacity_layers_scale_sub_quadratically_and_alias_heap() {
    let small = flat_opacity_commands(250);
    let large = flat_opacity_commands(2_000);
    let limits = PlanLimits::default();

    // Warm up allocator / thread-local validation scratch.
    let _ = plan_paint_with(EXTENT, Oklch::TRANSPARENT, &small, limits).unwrap();

    let t_small_start = Instant::now();
    let small_plan = plan_paint_with(EXTENT, Oklch::TRANSPARENT, &small, limits).unwrap();
    let t_small = t_small_start.elapsed();

    let t_large_start = Instant::now();
    let large_plan = plan_paint_with(EXTENT, Oklch::TRANSPARENT, &large, limits).unwrap();
    let t_large = t_large_start.elapsed();

    assert_eq!(validate(&small_plan), Ok(()));
    assert_eq!(validate(&large_plan), Ok(()));
    assert_eq!(large_plan.textures.len(), 2_000);

    // Sibling opacity layers reuse the same aligned heap slot.
    let one_layer = large_plan.textures[0]
        .bytes()
        .next_multiple_of(limits.heap_alignment);
    assert_eq!(large_plan.heap_bytes, one_layer);
    assert!(large_plan.textures.iter().all(|t| t.heap_offset == 0));

    let alias_count = large_plan
        .passes
        .iter()
        .flat_map(|pass| pass.barriers.iter())
        .filter(|barrier| matches!(barrier, Barrier::Alias { .. }))
        .count();
    assert_eq!(alias_count, 1_999);

    // 8x layer count should stay well below quadratic (64x) scaling.
    let small_us = t_small.as_micros().max(1);
    let large_us = t_large.as_micros().max(1);
    assert!(
        large_us < small_us * 25,
        "expected sub-quadratic scaling: 250 layers took {t_small:?}, 2000 layers took {t_large:?}"
    );
}

#[test]
fn nested_opacity_layers_plan_and_validate_at_1000_depth() {
    // paint.rs recurses per nested scope; debug test threads have a small default stack.
    let handle = std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            let commands = nested_opacity_commands(1_000);
            let limits = PlanLimits::default();

            let plan = plan_paint_with(EXTENT, Oklch::TRANSPARENT, &commands, limits).unwrap();
            assert_eq!(validate(&plan), Ok(()));
            assert_eq!(plan.textures.len(), 1_000);

            // All nested layers overlap in lifetime, so every layer gets a distinct offset.
            let mut offsets: Vec<u64> = plan.textures.iter().map(|t| t.heap_offset).collect();
            offsets.sort_unstable();
            offsets.dedup();
            assert_eq!(offsets.len(), 1_000);

            let alias_count = plan
                .passes
                .iter()
                .flat_map(|pass| pass.barriers.iter())
                .filter(|barrier| matches!(barrier, Barrier::Alias { .. }))
                .count();
            assert_eq!(alias_count, 0);
        })
        .unwrap();
    handle.join().unwrap();
}

#[test]
fn render_graph_batching_merging_coalescing_and_multi_segment_aliasing() {
    let mut graph = RenderGraph::new(EXTENT, Oklch::BLACK);
    let small_ext = Extent::new(64, 64); // 64*64*8 = 32 KiB -> 64 KiB aligned
    let large_ext = Extent::new(128, 128); // 128*128*8 = 128 KiB -> 128 KiB aligned

    // Create 1,000 targets with interleaved draws and composites.
    let mut targets = Vec::with_capacity(1_000);
    for i in 0..1_000 {
        let ext = if i % 3 == 0 { large_ext } else { small_ext };
        let tex = graph.create(ext, TextureFormat::Rgba16Float);
        targets.push(tex);
    }

    // Batch draws into each target, with two draws per target to exercise find_batch.
    for (i, &tex) in targets.iter().enumerate() {
        graph.draw_quad(tex, quad_instance(0.0, 0.0));
        graph.draw_quad(tex, quad_instance(20.0, 0.0));
        // Composite every second target immediately, leaving odd targets alive briefly
        // to exercise free-list fragmentation and coalescing.
        if i % 2 == 0 {
            graph.push(composite(tex));
        } else if i >= 3 {
            graph.push(composite(targets[i - 2]));
        }
    }
    graph.push(composite(targets[999]));

    let (plan, stats) = graph.plan_with_stats(PlanLimits::default()).unwrap();
    assert_eq!(validate(&plan), Ok(()));
    assert_eq!(plan.textures.len(), 1_000);
    assert_eq!(stats.merged_passes, 1_000);
    assert!(stats.aliased_bytes_saved > 0);

    // Every texture allocated after the initial few should reuse heap memory.
    let naive_min = 1_000u64 * 64 * 1024;
    assert!(
        plan.heap_bytes < naive_min / 10,
        "expected strong heap aliasing reuse, got heap_bytes = {}",
        plan.heap_bytes
    );
}

#[test]
fn large_texture_overlapping_multiple_retired_segments_aliases_latest_predecessor() {
    let mut graph = RenderGraph::new(EXTENT, Oklch::BLACK);
    let small_ext = Extent::new(64, 64); // 32 KiB -> 64 KiB aligned
    let large_ext = Extent::new(256, 128); // 256 KiB -> 256 KiB aligned

    // Allocate 4 small textures concurrently so they occupy [0, 64K), [64K, 128K), [128K, 192K), [192K, 256K).
    let t0 = graph.create(small_ext, TextureFormat::Rgba16Float);
    let t1 = graph.create(small_ext, TextureFormat::Rgba16Float);
    let t2 = graph.create(small_ext, TextureFormat::Rgba16Float);
    let t3 = graph.create(small_ext, TextureFormat::Rgba16Float);

    graph.draw_quad(t0, quad_instance(0.0, 0.0));
    graph.draw_quad(t1, quad_instance(0.0, 0.0));
    graph.draw_quad(t2, quad_instance(0.0, 0.0));
    graph.draw_quad(t3, quad_instance(0.0, 0.0));

    // Retire them in non-offset order: t2, t0, t3, then t1 last.
    graph.push(composite(t2));
    graph.push(composite(t0));
    graph.push(composite(t3));
    graph.push(composite(t1));

    // Now allocate a 256 KiB texture that spans all four coalesced slots starting at offset 0.
    let big = graph.create(large_ext, TextureFormat::Rgba16Float);
    graph.draw_quad(big, quad_instance(0.0, 0.0));
    graph.push(composite(big));

    let plan = graph.plan(PlanLimits::default()).unwrap();
    assert_eq!(validate(&plan), Ok(()));

    let TextureRef::Transient(t1_id) = t1 else {
        unreachable!()
    };
    let TextureRef::Transient(big_id) = big else {
        unreachable!()
    };
    assert_eq!(plan.texture(big_id).unwrap().heap_offset, 0);
    assert_eq!(plan.heap_bytes, 256 * 1024);

    // The alias barrier for `big` must reference `t1` (the latest-ending overlapping predecessor).
    let alias = plan
        .passes
        .iter()
        .flat_map(|pass| pass.barriers.iter())
        .find(|barrier| matches!(barrier, Barrier::Alias { after, .. } if *after == big_id));
    assert_eq!(
        alias,
        Some(&Barrier::Alias {
            before: t1_id,
            after: big_id,
        })
    );
}
