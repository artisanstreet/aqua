#![cfg(target_os = "linux")]

mod support;

use std::time::Instant;

use aqua_core::geometry::Rect;
use aqua_core::Oklch;
use aqua_gpu_ref::conformance::assets::{standard_uploads, ATLAS, PHOTO};
use aqua_gpu_ref::conformance::cases::{build, hex, quad, shadow, Case, STANDARD};
use aqua_gpu_ref::conformance::{compare, Session, Tolerance};
use aqua_gpu_ref::RefBackend;
use aqua_gpu_vulkan::scene::{AdapterPreference, OffscreenBackend, SurfaceFormat};
use aqua_graph::{
    Coverage, CustomShaderId, Extent, Glyph, GlyphList, GlyphRun, Image, LoadOp, PaintCommand,
    Pass, PassKind, PlanLimits, RenderGraph, ShaderId, SolidColor, SolidInstance, TextureFormat,
    TextureRef,
};

fn solid_pass(bounds: Rect, color: Oklch, write: TextureRef, load: LoadOp) -> Pass {
    Pass {
        kind: PassKind::Solids {
            instances: vec![SolidInstance {
                bounds,
                fill: SolidColor::Oklch(color),
            }],
        },
        reads: vec![],
        writes: vec![write],
        load,
        constants: vec![],
        barriers: vec![],
    }
}

fn interleaved_ui_case() -> Case {
    let commands = vec![
        quad(4.0, 4.0, 88.0, 64.0, "#243040", 1.0, 6.0, 1.0),
        shadow(
            Rect {
                x: 12.0,
                y: 12.0,
                w: 72.0,
                h: 48.0,
            },
            6.0,
            [2.0, 4.0],
            4.0,
            0.0,
            "#000000",
            0.45,
        ),
        quad(12.0, 12.0, 72.0, 48.0, "#384c66", 1.0, 6.0, 1.0),
        PaintCommand::Glyphs(GlyphRun {
            ink: None,
            atlas: ATLAS,
            coverage: Coverage::Text,
            glyphs: GlyphList::from(vec![
                Glyph {
                    bounds: Rect {
                        x: 18.0,
                        y: 18.0,
                        w: 14.0,
                        h: 14.0,
                    },
                    texels: Rect {
                        x: 0.0,
                        y: 0.0,
                        w: 8.0,
                        h: 8.0,
                    },
                    color: hex("#f0f4f8", 1.0),
                },
                Glyph {
                    bounds: Rect {
                        x: 34.0,
                        y: 18.0,
                        w: 14.0,
                        h: 14.0,
                    },
                    texels: Rect {
                        x: 8.0,
                        y: 0.0,
                        w: 8.0,
                        h: 8.0,
                    },
                    color: hex("#f0f4f8", 1.0),
                },
            ]),
        }),
        PaintCommand::Image(Image {
            source: PHOTO,
            bounds: Rect {
                x: 54.0,
                y: 18.0,
                w: 24.0,
                h: 24.0,
            },
            texels: Rect {
                x: 0.0,
                y: 0.0,
                w: 16.0,
                h: 16.0,
            },
            radius: 4.0,
        }),
        quad(18.0, 46.0, 60.0, 10.0, "#d97742", 0.9, 3.0, 0.0),
    ];
    build("interleaved_ui", STANDARD, hex("#12161c", 1.0), &commands)
}

fn verify_case(backend: &mut OffscreenBackend, case: &Case, tolerance: Tolerance) {
    let mut reference = RefBackend::new();
    let expected = Session::new(&mut reference).render_case(case).unwrap();
    let actual = Session::new(backend).render_case(case).unwrap();
    let comparison = compare(&case.plan, &expected, &actual, tolerance);
    assert!(
        comparison.passed(),
        "{}: interior {}, soft {}, edge {}",
        case.name,
        comparison.interior_max,
        comparison.soft_max,
        comparison.edge_max
    );
}

#[test]
fn interleaved_surface_passes_coalesce_into_one_render_pass() {
    let Some(mut backend) = support::open(AdapterPreference::Software, SurfaceFormat::Rgba16Float)
    else {
        return;
    };
    let case = interleaved_ui_case();
    assert!(
        case.plan.passes.len() > 1,
        "expected multiple logical passes, got {}",
        case.plan.passes.len()
    );
    verify_case(&mut backend, &case, Tolerance::default());
    let stats = backend.last_scene_stats();
    assert_eq!(stats.passes as usize, case.plan.passes.len());
    assert_eq!(
        stats.render_passes, 1,
        "consecutive same-target surface graphics passes should coalesce into 1 hardware render pass"
    );
    support::assert_clean(&backend);
}

#[test]
fn compute_copy_and_target_switches_split_and_resume_render_passes() {
    let Some(mut backend) = support::open(AdapterPreference::Software, SurfaceFormat::Rgba16Float)
    else {
        return;
    };

    // 1. Intervening transient target switch (Layer push/pop splits Surface -> Transient -> Surface).
    let layer_commands = vec![
        quad(4.0, 4.0, 88.0, 64.0, "#243040", 1.0, 4.0, 0.0),
        PaintCommand::PushOpacity(0.75),
        quad(20.0, 16.0, 56.0, 40.0, "#4ea8de", 1.0, 4.0, 0.0),
        shadow(
            Rect {
                x: 24.0,
                y: 20.0,
                w: 48.0,
                h: 32.0,
            },
            4.0,
            [1.0, 2.0],
            3.0,
            0.0,
            "#000000",
            0.4,
        ),
        PaintCommand::PopOpacity,
        quad(30.0, 26.0, 36.0, 20.0, "#f4a261", 1.0, 2.0, 0.0),
    ];
    let layer_case = build(
        "target_switch",
        STANDARD,
        hex("#101418", 1.0),
        &layer_commands,
    );
    verify_case(&mut backend, &layer_case, Tolerance::default());
    let layer_stats = backend.last_scene_stats();
    // Group 1: Surface (first quad), Group 2: Transient(0) (quad + shadow), Group 3: Surface (LayerOver + last quad).
    assert_eq!(layer_stats.render_passes, 3);
    assert!(layer_stats.passes > layer_stats.render_passes);

    // 2. Intervening same-format Copy on Rgba16Float (Surface -> Copy to Transient -> Surface).
    let extent = Extent {
        width: 64,
        height: 64,
    };
    let mut graph = RenderGraph::new(extent, hex("#101820", 1.0));
    let temp = graph.create(extent, TextureFormat::Rgba16Float);
    graph.push(solid_pass(
        Rect {
            x: 4.0,
            y: 4.0,
            w: 24.0,
            h: 24.0,
        },
        hex("#e63946", 1.0),
        TextureRef::Surface,
        LoadOp::Clear(hex("#101820", 1.0)),
    ));
    graph.push(Pass {
        kind: PassKind::Copy {
            sampling: aqua_graph::CopySampling::Region,
            source_origin: [0, 0],
            dest_origin: [0, 0],
            size: extent,
        },
        reads: vec![TextureRef::Surface],
        writes: vec![temp],
        load: LoadOp::DontCare,
        constants: vec![],
        barriers: vec![],
    });
    graph.push(Pass {
        kind: PassKind::Fullscreen {
            shader: ShaderId::LayerOver,
            opacity: 0.5,
        },
        reads: vec![temp],
        writes: vec![TextureRef::Surface],
        load: LoadOp::Load,
        constants: vec![],
        barriers: vec![],
    });
    graph.push(solid_pass(
        Rect {
            x: 32.0,
            y: 32.0,
            w: 24.0,
            h: 24.0,
        },
        hex("#2a9d8f", 1.0),
        TextureRef::Surface,
        LoadOp::Load,
    ));
    let copy_case = Case {
        name: "same_format_copy_split".into(),
        plan: graph.plan(PlanLimits::default()).unwrap(),
        uploads: standard_uploads(),
        scene: None,
    };
    verify_case(&mut backend, &copy_case, Tolerance::default());
    let copy_stats = backend.last_scene_stats();
    // 1: Surface before same-format Copy, [same-format Copy], 2: Surface (LayerOver + Solids coalesced).
    assert_eq!(copy_stats.render_passes, 2);
    assert_eq!(copy_stats.passes, 4);

    // 3. Intervening PassKind::Compute (builtin ROW_BOX_BLUR).
    let mut graph = RenderGraph::new(extent, hex("#101820", 1.0));
    let src = graph.create(extent, TextureFormat::Rgba16Float);
    let dst = graph.create(extent, TextureFormat::Rgba16Float);
    graph.push(solid_pass(
        Rect {
            x: 8.0,
            y: 8.0,
            w: 48.0,
            h: 48.0,
        },
        hex("#457b9d", 1.0),
        src,
        LoadOp::Clear(Oklch::TRANSPARENT),
    ));
    graph.push(Pass {
        kind: PassKind::Compute {
            shader: ShaderId::Custom(CustomShaderId(1)),
            groups: [1, extent.height, 1],
            params: [2.0, extent.width as f32, extent.height as f32, 0.0],
        },
        reads: vec![src],
        writes: vec![dst],
        load: LoadOp::DontCare,
        constants: vec![],
        barriers: vec![],
    });
    graph.push(Pass {
        kind: PassKind::Fullscreen {
            shader: ShaderId::LayerOver,
            opacity: 1.0,
        },
        reads: vec![dst],
        writes: vec![TextureRef::Surface],
        load: LoadOp::Clear(hex("#101820", 1.0)),
        constants: vec![],
        barriers: vec![],
    });
    graph.push(solid_pass(
        Rect {
            x: 20.0,
            y: 20.0,
            w: 24.0,
            h: 24.0,
        },
        hex("#f4a261", 1.0),
        TextureRef::Surface,
        LoadOp::Load,
    ));
    let compute_case = Case {
        name: "compute_split_and_resume".into(),
        plan: graph.plan(PlanLimits::default()).unwrap(),
        uploads: standard_uploads(),
        scene: None,
    };
    verify_case(&mut backend, &compute_case, Tolerance::default());
    let compute_stats = backend.last_scene_stats();
    // 1: Transient(src) draw, [compute dispatch], 2: Surface (LayerOver + Solids coalesced!).
    assert_eq!(compute_stats.render_passes, 2);
    assert_eq!(compute_stats.passes, 4);

    support::assert_clean(&backend);
}

#[test]
fn mid_sequence_clear_splits_render_pass() {
    let Some(mut backend) = support::open(AdapterPreference::Software, SurfaceFormat::Rgba16Float)
    else {
        return;
    };
    let extent = Extent {
        width: 64,
        height: 64,
    };
    let mut graph = RenderGraph::new(extent, hex("#000000", 1.0));
    graph.push(solid_pass(
        Rect {
            x: 0.0,
            y: 0.0,
            w: 64.0,
            h: 64.0,
        },
        hex("#e63946", 1.0),
        TextureRef::Surface,
        LoadOp::Clear(hex("#111111", 1.0)),
    ));
    graph.push(solid_pass(
        Rect {
            x: 16.0,
            y: 16.0,
            w: 32.0,
            h: 32.0,
        },
        hex("#2a9d8f", 1.0),
        TextureRef::Surface,
        LoadOp::Clear(hex("#1d3557", 1.0)),
    ));
    let case = Case {
        name: "mid_sequence_clear".into(),
        plan: graph.plan(PlanLimits::default()).unwrap(),
        uploads: standard_uploads(),
        scene: None,
    };
    verify_case(&mut backend, &case, Tolerance::default());
    let stats = backend.last_scene_stats();
    assert_eq!(stats.passes, 2);
    assert_eq!(stats.render_passes, 2);
    support::assert_clean(&backend);
}

#[test]
fn format_converting_copy_coalesces_with_surface_passes_and_updates_scissor() {
    let Some(mut backend) = support::open(AdapterPreference::Software, SurfaceFormat::Rgba16Float)
    else {
        return;
    };
    let extent = Extent {
        width: 64,
        height: 64,
    };
    let mut graph = RenderGraph::new(extent, hex("#101820", 1.0));
    let temp = graph.create(extent, TextureFormat::Rgba8Unorm);
    // Pass 0: Draw to Surface (Rgba16Float).
    graph.push(solid_pass(
        Rect {
            x: 0.0,
            y: 0.0,
            w: 64.0,
            h: 64.0,
        },
        hex("#e76f51", 1.0),
        TextureRef::Surface,
        LoadOp::Clear(hex("#101820", 1.0)),
    ));
    // Pass 1..3 on Transient(temp) (Rgba8Unorm): Solids -> format-converting Copy (sub-rect scissor) -> Solids (full scissor).
    graph.push(solid_pass(
        Rect {
            x: 4.0,
            y: 4.0,
            w: 56.0,
            h: 56.0,
        },
        hex("#264653", 1.0),
        temp,
        LoadOp::Clear(Oklch::TRANSPARENT),
    ));
    graph.push(Pass {
        kind: PassKind::Copy {
            sampling: aqua_graph::CopySampling::Region,
            source_origin: [0, 0],
            dest_origin: [16, 16],
            size: Extent {
                width: 32,
                height: 32,
            },
        },
        reads: vec![TextureRef::Surface],
        writes: vec![temp],
        load: LoadOp::Load,
        constants: vec![],
        barriers: vec![],
    });
    graph.push(solid_pass(
        Rect {
            x: 4.0,
            y: 4.0,
            w: 10.0,
            h: 10.0,
        },
        hex("#e9c46a", 1.0),
        temp,
        LoadOp::Load,
    ));
    // Pass 4: Composite Transient(temp) back to Surface.
    graph.push(Pass {
        kind: PassKind::Fullscreen {
            shader: ShaderId::LayerOver,
            opacity: 1.0,
        },
        reads: vec![temp],
        writes: vec![TextureRef::Surface],
        load: LoadOp::Clear(hex("#101820", 1.0)),
        constants: vec![],
        barriers: vec![],
    });
    let case = Case {
        name: "format_converting_copy_scissor".into(),
        plan: graph.plan(PlanLimits::default()).unwrap(),
        uploads: standard_uploads(),
        scene: None,
    };
    let eight_bit = Tolerance {
        interior: 6,
        soft: 16,
        edge: 64,
        edge_band: 2,
    };
    verify_case(&mut backend, &case, eight_bit);
    let stats = backend.last_scene_stats();
    // 1: Surface initial, 2: Transient(temp) (Solids + format-converting Copy + Solids coalesced!), 3: Surface composite.
    assert_eq!(stats.passes, 5);
    assert_eq!(stats.render_passes, 3);
    support::assert_clean(&backend);
}

#[test]
fn benchmark_interleaved_ui_frame() {
    let Some(mut backend) = support::open(AdapterPreference::Software, SurfaceFormat::Rgba16Float)
    else {
        return;
    };
    let mut commands = Vec::new();
    for row in 0..8 {
        let y = 4.0 + row as f32 * 8.0;
        commands.push(shadow(
            Rect {
                x: 4.0,
                y,
                w: 88.0,
                h: 6.0,
            },
            2.0,
            [1.0, 1.0],
            2.0,
            0.0,
            "#000000",
            0.3,
        ));
        commands.push(quad(4.0, y, 88.0, 6.0, "#2b3a4a", 1.0, 2.0, 0.5));
        commands.push(PaintCommand::Glyphs(GlyphRun {
            ink: None,
            atlas: ATLAS,
            coverage: Coverage::Text,
            glyphs: GlyphList::from(vec![Glyph {
                bounds: Rect {
                    x: 8.0,
                    y,
                    w: 6.0,
                    h: 6.0,
                },
                texels: Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 8.0,
                    h: 8.0,
                },
                color: hex("#ffffff", 1.0),
            }]),
        }));
        commands.push(PaintCommand::Image(Image {
            source: PHOTO,
            bounds: Rect {
                x: 78.0,
                y,
                w: 6.0,
                h: 6.0,
            },
            texels: Rect {
                x: 0.0,
                y: 0.0,
                w: 16.0,
                h: 16.0,
            },
            radius: 1.0,
        }));
    }
    let case = build(
        "bench_interleaved_ui",
        STANDARD,
        hex("#12161c", 1.0),
        &commands,
    );
    let mut session = Session::new(&mut backend);
    let _ = session.render_case(&case).unwrap();
    let iterations = 40u32;
    let started = Instant::now();
    for _ in 0..iterations {
        let _ = session.render_case(&case).unwrap();
    }
    let elapsed = started.elapsed();
    let stats = backend.last_scene_stats();
    eprintln!(
        "vulkan bench_interleaved_ui: passes={} render_passes={} draws={} barriers={} avg_ms={:.3}",
        stats.passes,
        stats.render_passes,
        stats.draws,
        stats.barriers,
        elapsed.as_secs_f64() * 1000.0 / iterations as f64
    );
    assert!(stats.passes > 10);
    assert_eq!(stats.render_passes, 1);
    support::assert_clean(&backend);
}
