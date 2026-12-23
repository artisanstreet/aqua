use aqua_core::{geometry::Rect, Oklch};
use aqua_graph::{
    depth_for, plan_paint, plan_repaint_parts, validate, BackdropBlur, Barrier, Blend, BlurDepth,
    BlurMask, ColorMatrix, Coverage, Extent, Glyph, GlyphRun, LoadOp, PaintCommand, PassKind,
    PlanError, PlanLimits, Quad, Repaint, ResourceState, ShaderId, TextureHandle, TextureRef,
};

const EXTENT: Extent = Extent {
    width: 64,
    height: 64,
};

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

fn quad_at(x: f32, y: f32) -> PaintCommand {
    PaintCommand::Quad(Quad {
        bounds: rect(x, y, 10.0, 10.0),
        radius: 0.0,
        border_width: 0.0,
        fill: Oklch::WHITE,
        border_color: Oklch::WHITE,
    })
}

fn quad() -> PaintCommand {
    quad_at(0.0, 0.0)
}

fn clip(x: f32, w: f32) -> PaintCommand {
    PaintCommand::PushClip(rect(x, 0.0, w, 64.0))
}

fn layered() -> Vec<PaintCommand> {
    vec![
        PaintCommand::PushOpacity(0.5),
        quad(),
        quad(),
        PaintCommand::PopOpacity,
    ]
}

fn plan(commands: &[PaintCommand]) -> aqua_graph::FramePlan {
    plan_paint(EXTENT, Oklch::TRANSPARENT, commands).unwrap()
}

#[test]
fn consecutive_quads_share_one_pass() {
    let plan = plan(&[quad(), quad_at(20.0, 0.0), quad_at(40.0, 0.0)]);
    assert_eq!(plan.passes.len(), 1);
    assert_eq!(plan.instance_count(), 3);
    assert!(plan.textures.is_empty());
}

#[test]
fn groups_of_disjoint_children_fold_opacity_into_instances() {
    let plan = plan(&[
        PaintCommand::PushOpacity(0.5),
        quad_at(0.0, 0.0),
        quad_at(20.0, 0.0),
        PaintCommand::PushOpacity(0.5),
        quad_at(40.0, 0.0),
        PaintCommand::PopOpacity,
        PaintCommand::PopOpacity,
    ]);
    assert!(plan.textures.is_empty());
    let PassKind::Instanced { instances, .. } = &plan.passes[0].kind else {
        panic!("instanced pass expected");
    };
    let opacities: Vec<f32> = instances.iter().map(|instance| instance.opacity).collect();
    assert_eq!(opacities, vec![0.5, 0.5, 0.25]);
}

#[test]
fn groups_of_overlapping_children_get_a_layer() {
    let plan = plan(&layered());
    assert_eq!(plan.textures.len(), 1);
    assert_eq!(plan.passes.len(), 2);
    assert_eq!(plan.textures[0].extent, Extent::new(10, 10));
    let PassKind::Images { instances } = &plan.passes[1].kind else {
        panic!("bounded layer composite expected");
    };
    assert_eq!(instances[0].opacity, 0.5);
    assert_eq!(instances[0].blend, Blend::Over);
    assert_eq!(instances[0].bounds, rect(0.0, 0.0, 10.0, 10.0));
}

#[test]
fn layer_content_is_drawn_in_layer_local_coordinates() {
    let plan = plan(&[
        PaintCommand::PushOpacity(0.5),
        quad_at(20.0, 30.0),
        quad_at(25.0, 33.0),
        PaintCommand::PopOpacity,
    ]);
    assert_eq!(plan.textures[0].extent, Extent::new(15, 13));
    let PassKind::Instanced { instances, .. } = &plan.passes[0].kind else {
        panic!("layer content expected first");
    };
    assert_eq!(instances[0].bounds, rect(0.0, 0.0, 10.0, 10.0));
    assert_eq!(instances[1].bounds, rect(5.0, 3.0, 10.0, 10.0));
    let PassKind::Images { instances } = &plan.passes[1].kind else {
        panic!("composite expected");
    };
    assert_eq!(instances[0].bounds, rect(20.0, 30.0, 15.0, 13.0));
}

#[test]
fn layers_covering_the_target_keep_the_fullscreen_composite() {
    let plan = plan(&[
        PaintCommand::PushOpacity(0.5),
        PaintCommand::Quad(Quad {
            bounds: rect(0.0, 0.0, 64.0, 64.0),
            radius: 0.0,
            border_width: 0.0,
            fill: Oklch::WHITE,
            border_color: Oklch::WHITE,
        }),
        quad(),
        PaintCommand::PopOpacity,
    ]);
    assert!(matches!(
        plan.passes[1].kind,
        PassKind::Fullscreen {
            shader: ShaderId::LayerOver,
            opacity
        } if opacity == 0.5
    ));
}

#[test]
fn rounded_clips_isolate_their_children_and_clip_the_composite() {
    let plan = plan(&[
        PaintCommand::PushRoundedClip {
            rect: rect(4.5, 6.0, 30.0, 20.0),
            radius: 8.0,
        },
        quad_at(0.0, 0.0),
        quad_at(20.0, 10.0),
        PaintCommand::PopClip,
    ]);
    assert_eq!(validate(&plan), Ok(()));
    assert_eq!(plan.textures.len(), 1);
    let layer = plan.textures[0].extent;
    assert!(layer.width < EXTENT.width && layer.height < EXTENT.height);
    let PassKind::Images { instances } = &plan.passes.last().unwrap().kind else {
        panic!("rounded composite expected");
    };
    assert_eq!(instances[0].clip, Some(rect(4.5, 6.0, 30.0, 20.0)));
    assert_eq!(instances[0].clip_radius, 8.0);
    assert_eq!(instances[0].blend, Blend::Over);
}

fn quad_with(bounds: Rect, radius: f32) -> PaintCommand {
    PaintCommand::Quad(Quad {
        bounds,
        radius,
        border_width: 0.0,
        fill: Oklch::WHITE,
        border_color: Oklch::WHITE,
    })
}

fn clipped_layers(content: PaintCommand) -> usize {
    let plan = plan(&[
        PaintCommand::PushCornerClip {
            rect: rect(4.0, 4.0, 56.0, 40.0),
            radii: aqua_graph::paint::rounded::Radii {
                top_left: 12.0,
                top_right: 12.0,
                bottom_right: 0.0,
                bottom_left: 12.0,
            },
        },
        content,
        PaintCommand::PopClip,
    ]);
    assert_eq!(validate(&plan), Ok(()));
    plan.textures.len()
}

#[test]
fn rounded_clips_layer_only_content_that_crosses_their_curves() {
    assert_eq!(
        clipped_layers(quad_with(rect(20.0, 16.0, 10.0, 10.0), 0.0)),
        0
    );
    assert_eq!(
        clipped_layers(quad_with(rect(9.0, 9.0, 10.0, 10.0), 0.0)),
        0
    );
    assert_eq!(
        clipped_layers(quad_with(rect(4.0, 4.0, 56.0, 40.0), 12.0)),
        0
    );
    assert_eq!(
        clipped_layers(quad_with(rect(50.0, 34.0, 10.0, 10.0), 0.0)),
        0
    );
    assert_eq!(
        clipped_layers(quad_with(rect(5.0, 5.0, 10.0, 10.0), 0.0)),
        1
    );
    assert_eq!(
        clipped_layers(quad_with(rect(4.0, 4.0, 56.0, 40.0), 8.0)),
        1
    );
    assert_eq!(
        clipped_layers(quad_with(rect(0.0, 0.0, 64.0, 64.0), 12.0)),
        1
    );
}

#[test]
fn rounded_clip_with_no_radius_is_a_plain_clip() {
    let plan = plan(&[
        PaintCommand::PushRoundedClip {
            rect: rect(0.0, 0.0, 30.0, 20.0),
            radius: 0.0,
        },
        quad(),
        PaintCommand::PopClip,
    ]);
    assert!(plan.textures.is_empty());
    let PassKind::Instanced { instances, .. } = &plan.passes[0].kind else {
        panic!("direct draw expected");
    };
    assert_eq!(instances[0].clip, Some(rect(0.0, 0.0, 30.0, 20.0)));
}

#[test]
fn color_matrix_effect_filters_a_bounded_layer() {
    let plan = plan(&[
        PaintCommand::PushColorMatrix {
            bounds: rect(8.0, 8.0, 20.0, 12.0),
            matrix: ColorMatrix::saturation(0.0),
        },
        quad_at(8.0, 8.0),
        PaintCommand::PopColorMatrix,
    ]);
    assert_eq!(validate(&plan), Ok(()));
    let filter = plan
        .passes
        .iter()
        .find_map(|pass| match &pass.kind {
            PassKind::Filter {
                shader: ShaderId::ColorMatrix,
                params,
            } => Some(*params),
            _ => None,
        })
        .expect("color matrix pass");
    assert_eq!(filter.region, rect(0.0, 0.0, 20.0, 12.0));
    assert_eq!(filter.matrix, ColorMatrix::saturation(0.0));
    assert_eq!(plan.textures[0].extent, Extent::new(20, 12));
}

#[test]
fn mismatched_effect_pops_are_rejected() {
    let result = plan_paint(
        EXTENT,
        Oklch::TRANSPARENT,
        &[
            PaintCommand::PushColorMatrix {
                bounds: rect(0.0, 0.0, 8.0, 8.0),
                matrix: ColorMatrix::IDENTITY,
            },
            PaintCommand::PopContentBlur,
        ],
    );
    assert_eq!(result.unwrap_err(), PlanError::UnbalancedPop);
}

#[test]
fn backdrop_blur_replaces_instead_of_blending() {
    let plan = plan(&[quad(), backdrop(10.0)]);
    let PassKind::Images { instances } = &plan.passes.last().unwrap().kind else {
        panic!("backdrop composite expected");
    };
    assert_eq!(instances[0].blend, Blend::Replace);
    assert_eq!(instances[0].radius, 6.0);
}

#[test]
fn plans_that_never_touch_the_surface_still_clear_it() {
    let plan = plan_paint(EXTENT, Oklch::WHITE, &[]).unwrap();
    assert_eq!(plan.passes.len(), 1);
    assert!(plan.passes[0].is_clear());
    assert_eq!(plan.passes[0].load, LoadOp::Clear(Oklch::WHITE));
    assert_eq!(validate(&plan), Ok(()));
}

#[test]
fn drawing_plans_clear_through_the_first_draw_instead_of_an_extra_pass() {
    let plan = plan(&[quad()]);
    assert_eq!(plan.passes.len(), 1);
    assert!(!plan.passes[0].is_clear());
    assert!(matches!(plan.passes[0].load, LoadOp::Clear(_)));
}

#[test]
fn sibling_layers_alias_and_nested_layers_do_not() {
    let mut commands = vec![
        PaintCommand::PushOpacity(0.5),
        quad(),
        quad(),
        PaintCommand::PushOpacity(0.5),
        quad(),
        quad(),
        PaintCommand::PopOpacity,
        PaintCommand::PopOpacity,
    ];
    commands.extend(layered());
    let plan = plan(&commands);
    let offsets: Vec<u64> = plan
        .textures
        .iter()
        .map(|texture| texture.heap_offset)
        .collect();
    assert_eq!(plan.textures.len(), 3);
    assert_eq!(offsets.iter().filter(|offset| **offset == 0).count(), 2);
    assert!(offsets.iter().any(|offset| *offset > 0));
    let one_layer = plan.textures[0].bytes().next_multiple_of(64 * 1024);
    assert_eq!(plan.heap_bytes, 2 * one_layer);
}

#[test]
fn aliased_reuse_carries_an_alias_barrier_and_a_clear() {
    let mut commands = layered();
    commands.extend(layered());
    let plan = plan(&commands);
    let reused = plan
        .passes
        .iter()
        .flat_map(|pass| pass.barriers.iter())
        .filter(|barrier| matches!(barrier, Barrier::Alias { .. }))
        .count();
    assert_eq!(reused, 1);
    assert_eq!(plan.textures[0].heap_offset, plan.textures[1].heap_offset);
    assert_eq!(validate(&plan), Ok(()));
}

#[test]
fn surface_ends_presentable_after_render_target_use() {
    let plan = plan(&[quad()]);
    let transitions: Vec<_> = plan
        .passes
        .iter()
        .flat_map(|pass| pass.barriers.iter())
        .collect();
    assert_eq!(
        transitions,
        vec![&Barrier::Transition {
            resource: TextureRef::Surface,
            from: ResourceState::Present,
            to: ResourceState::RenderTarget
        }]
    );
    assert_eq!(
        plan.final_barriers,
        vec![Barrier::Transition {
            resource: TextureRef::Surface,
            from: ResourceState::RenderTarget,
            to: ResourceState::Present
        }]
    );
}

#[test]
fn invisible_work_is_culled() {
    let plan = plan(&[
        PaintCommand::PushOpacity(0.5),
        PaintCommand::PopOpacity,
        clip(0.0, 5.0),
        clip(20.0, 5.0),
        quad(),
        PaintCommand::PopClip,
        PaintCommand::PopClip,
        quad_at(100.0, 100.0),
        quad_at(-50.0, 0.0),
        PaintCommand::PushOpacity(0.0),
        quad(),
        PaintCommand::PopOpacity,
    ]);
    assert_eq!(plan.passes.len(), 1);
    assert!(plan.passes[0].is_clear());
    assert!(plan.textures.is_empty());
}

#[test]
fn clips_intersect_into_instances() {
    let plan = plan(&[
        clip(0.0, 30.0),
        clip(10.0, 30.0),
        quad_at(15.0, 0.0),
        PaintCommand::PopClip,
        quad_at(15.0, 20.0),
        PaintCommand::PopClip,
    ]);
    let PassKind::Instanced { instances, .. } = &plan.passes[0].kind else {
        panic!("instanced pass expected");
    };
    let first = instances[0].clip.unwrap();
    assert_eq!((first.x, first.right()), (10.0, 30.0));
    assert_eq!(instances[1].clip.unwrap().right(), 30.0);
}

#[test]
fn several_repainted_parts_restore_everything_between_them_and_nothing_outside() {
    let commands = [quad(), quad_at(20.0, 0.0), quad_at(50.0, 50.0)];
    let part = |x: f32| Repaint {
        shown: rect(x, 0.0, 10.0, 10.0),
        drawn: rect(x, 0.0, 12.0, 12.0),
    };
    let planned = |parts: &[Repaint]| {
        plan_repaint_parts(
            EXTENT,
            Oklch::BLACK,
            &commands,
            parts,
            PlanLimits::default(),
        )
        .unwrap()
    };
    let together = Repaint {
        shown: rect(0.0, 0.0, 30.0, 10.0),
        drawn: rect(0.0, 0.0, 32.0, 12.0),
    };
    assert_eq!(planned(&[part(0.0), part(20.0)]), planned(&[together]));
    assert_ne!(planned(&[together]), planned(&[]));
}

#[test]
fn unbalanced_scopes_are_rejected() {
    assert_eq!(
        plan_paint(EXTENT, Oklch::TRANSPARENT, &[PaintCommand::PopOpacity]).unwrap_err(),
        PlanError::UnbalancedPop
    );
    assert_eq!(
        plan_paint(
            EXTENT,
            Oklch::TRANSPARENT,
            &[PaintCommand::PushOpacity(0.5)]
        )
        .unwrap_err(),
        PlanError::UnclosedScope
    );
    assert_eq!(
        plan_paint(
            EXTENT,
            Oklch::TRANSPARENT,
            &[
                PaintCommand::PushClip(rect(0.0, 0.0, 1.0, 1.0)),
                PaintCommand::PopOpacity
            ]
        )
        .unwrap_err(),
        PlanError::UnbalancedPop
    );
}

#[test]
fn validation_catches_broken_plans() {
    let plan = plan(&layered());
    assert_eq!(validate(&plan), Ok(()));

    let mut reordered = plan.clone();
    reordered.passes.reverse();
    assert!(matches!(
        validate(&reordered),
        Err(PlanError::ReadBeforeWrite { .. })
    ));

    let mut surface_read = plan.clone();
    surface_read.passes[0].reads.push(TextureRef::Surface);
    assert!(matches!(
        validate(&surface_read),
        Err(PlanError::SurfaceRead { .. })
    ));

    let mut without_barriers = plan.clone();
    without_barriers.passes[1].barriers.clear();
    assert!(matches!(
        validate(&without_barriers),
        Err(PlanError::MissingBarrier { .. })
    ));

    let mut stuck = plan.clone();
    stuck.final_barriers.clear();
    assert_eq!(validate(&stuck), Err(PlanError::SurfaceNotPresented));

    let mut loads_garbage = plan.clone();
    loads_garbage.passes[0].load = aqua_graph::LoadOp::Load;
    assert!(matches!(
        validate(&loads_garbage),
        Err(PlanError::LoadOfUndefined { .. })
    ));

    let mut small_heap = plan.clone();
    small_heap.heap_bytes = 0;
    assert_eq!(validate(&small_heap), Err(PlanError::HeapTooSmall));
}

#[test]
fn colliding_aliases_are_rejected() {
    let mut commands = vec![
        PaintCommand::PushOpacity(0.5),
        quad(),
        quad(),
        PaintCommand::PushOpacity(0.5),
        quad(),
        quad(),
        PaintCommand::PopOpacity,
        PaintCommand::PopOpacity,
    ];
    commands.push(quad());
    let mut plan = plan(&commands);
    assert_eq!(validate(&plan), Ok(()));
    plan.textures[1].heap_offset = plan.textures[0].heap_offset;
    assert!(matches!(
        validate(&plan),
        Err(PlanError::AliasOverlap { .. })
    ));
}

fn backdrop(radius: f32) -> PaintCommand {
    PaintCommand::BackdropBlur(BackdropBlur {
        bounds: rect(8.0, 8.0, 40.0, 40.0),
        radius,
        corner_radius: 6.0,
        mask: None,
    })
}

fn shaders(plan: &aqua_graph::FramePlan, wanted: ShaderId) -> usize {
    plan.passes
        .iter()
        .filter(|pass| matches!(&pass.kind, PassKind::Filter { shader, .. } if *shader == wanted))
        .count()
}

#[test]
fn backdrop_blur_reads_the_parent_directly_and_composites_the_half_resolution_level() {
    let plan = plan(&[quad(), backdrop(20.0), quad_at(50.0, 50.0)]);
    assert_eq!(validate(&plan), Ok(()));
    assert!(plan
        .passes
        .iter()
        .all(|pass| !matches!(pass.kind, PassKind::Copy { .. })));
    let levels = shaders(&plan, ShaderId::BlurDown);
    assert_eq!(levels, 4);
    assert_eq!(shaders(&plan, ShaderId::BlurUp), levels - 1);
    let first = plan
        .passes
        .iter()
        .find(|pass| matches!(&pass.kind, PassKind::Filter { shader, .. } if *shader == ShaderId::BlurDown))
        .expect("first down pass");
    assert_eq!(first.reads, vec![TextureRef::Surface]);
    let composite = plan.passes.iter().rev().nth(1).expect("composite pass");
    let PassKind::Images { instances } = &composite.kind else {
        panic!("composite is an images pass");
    };
    assert_eq!(instances[0].bounds.w, 40.0);
    assert_eq!(instances[0].texels.w, 20.0);
    let sizes: Vec<u32> = plan
        .textures
        .iter()
        .map(|texture| texture.extent.width)
        .collect();
    assert_eq!(sizes[0], 20);
    assert_eq!(sizes.len(), levels);
    assert!(sizes.windows(2).all(|pair| pair[1] < pair[0]));
}

#[test]
fn shallow_backdrop_blur_keeps_the_full_resolution_output() {
    let plan = plan(&[quad(), backdrop(5.0), quad_at(50.0, 50.0)]);
    assert_eq!(validate(&plan), Ok(()));
    let levels = shaders(&plan, ShaderId::BlurDown);
    assert_eq!(levels, 2);
    assert_eq!(shaders(&plan, ShaderId::BlurUp), levels);
    let composite = plan.passes.iter().rev().nth(1).expect("composite pass");
    let PassKind::Images { instances } = &composite.kind else {
        panic!("composite is an images pass");
    };
    assert_eq!(instances[0].texels.w, instances[0].bounds.w);
    let separate: u64 = plan
        .textures
        .iter()
        .map(|texture| texture.bytes().next_multiple_of(64 * 1024))
        .sum();
    assert!(plan.heap_bytes < separate);
}

fn offset_of(depth: BlurDepth, radius: f32) -> (u32, f32) {
    match depth {
        BlurDepth::Single { levels } => (levels, radius / (1u32 << levels) as f32),
        BlurDepth::Mixed { lower, .. } => (lower + 1, radius / (1u32 << (lower + 1)) as f32),
    }
}

#[test]
fn single_depths_keep_the_effective_strength_equal_to_the_radius() {
    let size = Extent::new(512, 512);
    for radius in [0.5_f32, 1.5, 3.0, 5.0, 11.0, 20.0, 45.0] {
        let depth = depth_for(radius, size);
        let BlurDepth::Single { levels } = depth else {
            panic!("{radius} should be single depth");
        };
        let (_, offset) = offset_of(depth, radius);
        assert!(
            (offset * (1u32 << levels) as f32 - radius).abs() < 1e-3,
            "{radius}"
        );
    }
}

#[test]
fn blur_depth_crossfades_into_the_next_level_before_each_octave_boundary() {
    let size = Extent::new(512, 512);
    for octave in 1..5 {
        let boundary = (1u32 << (octave + 1)) as f32;
        let below = depth_for(boundary * 0.999, size);
        let above = depth_for(boundary * 1.001, size);
        let BlurDepth::Mixed { lower, weight } = below else {
            panic!("expected a crossfade below {boundary}");
        };
        assert_eq!(lower, octave);
        assert!(weight > 0.99, "{weight}");
        let BlurDepth::Single { levels } = above else {
            panic!("expected a single depth above {boundary}");
        };
        assert_eq!(levels, octave + 1);
        let (_, upper_offset) = offset_of(below, boundary * 0.999);
        let (_, next_offset) = offset_of(above, boundary * 1.001);
        assert!((upper_offset - next_offset).abs() < 0.01);
    }
}

#[test]
fn blur_depth_weight_never_decreases_inside_an_octave() {
    let size = Extent::new(512, 512);
    let mut last = 0.0f32;
    let mut radius = 4.0f32;
    while radius < 7.999 {
        let weight = match depth_for(radius, size) {
            BlurDepth::Single { .. } => 0.0,
            BlurDepth::Mixed { weight, .. } => weight,
        };
        assert!(weight >= last);
        last = weight;
        radius += 0.01;
    }
    assert!(last > 0.9);
}

#[test]
fn mixed_depth_blends_two_pyramids_with_replace_instances() {
    let plan = plan(&[
        quad(),
        PaintCommand::BackdropBlur(BackdropBlur {
            bounds: rect(8.0, 8.0, 40.0, 40.0),
            radius: 7.5,
            corner_radius: 0.0,
            mask: None,
        }),
    ]);
    assert_eq!(validate(&plan), Ok(()));
    assert_eq!(shaders(&plan, ShaderId::BlurDown), 5);
    let mix = plan
        .passes
        .iter()
        .find_map(|pass| match &pass.kind {
            PassKind::Images { instances } if instances.len() == 2 => Some(instances.clone()),
            _ => None,
        })
        .expect("mix pass");
    assert!(mix.iter().all(|image| image.blend == Blend::Replace));
    assert_eq!(mix[0].opacity, 1.0);
    assert!(mix[1].opacity > 0.0 && mix[1].opacity < 1.0);
}

#[test]
fn zero_radius_blur_draws_nothing_and_content_blur_passes_through() {
    let plan = plan(&[backdrop(0.0)]);
    assert_eq!(plan.passes.len(), 1);
    assert!(plan.passes[0].is_clear());
    let plan = plan_through();
    assert_eq!(plan.instance_count(), 1);
    assert!(plan.textures.is_empty());
}

fn plan_through() -> aqua_graph::FramePlan {
    plan(&[
        PaintCommand::PushContentBlur {
            bounds: rect(0.0, 0.0, 30.0, 30.0),
            radius: 0.0,
        },
        quad(),
        PaintCommand::PopContentBlur,
    ])
}

#[test]
fn content_blur_renders_children_to_a_layer_and_blurs_only_the_region() {
    let plan = plan(&[
        PaintCommand::PushContentBlur {
            bounds: rect(4.0, 4.0, 30.0, 30.0),
            radius: 4.0,
        },
        quad(),
        PaintCommand::PopContentBlur,
    ]);
    assert_eq!(validate(&plan), Ok(()));
    assert!(plan
        .passes
        .iter()
        .all(|pass| !matches!(pass.kind, PassKind::Copy { .. })));
    let first_filter = plan
        .passes
        .iter()
        .find_map(|pass| match &pass.kind {
            PassKind::Filter { params, .. } => Some(params.region),
            _ => None,
        })
        .unwrap();
    assert_eq!((first_filter.x, first_filter.w), (0.0, 30.0));
    assert_eq!(plan.textures[0].extent, Extent::new(30, 30));
}

#[test]
fn large_rounded_clips_layer_only_their_corners() {
    let extent = Extent::new(1024, 768);
    let clip_rect = rect(10.5, 20.25, 900.0, 700.0);
    let commands = [
        PaintCommand::PushRoundedClip {
            rect: clip_rect,
            radius: 12.0,
        },
        PaintCommand::Quad(Quad {
            bounds: rect(0.0, 0.0, 1024.0, 768.0),
            radius: 0.0,
            border_width: 0.0,
            fill: Oklch::WHITE,
            border_color: Oklch::WHITE,
        }),
        PaintCommand::PopClip,
    ];
    let plan = plan_paint(extent, Oklch::TRANSPARENT, &commands).unwrap();
    assert_eq!(validate(&plan), Ok(()));
    assert_eq!(plan.textures.len(), 4);
    assert!(plan
        .textures
        .iter()
        .all(|texture| texture.extent.width <= 16 && texture.extent.height <= 16));
    let direct: Vec<Rect> = plan
        .passes
        .iter()
        .filter(|pass| pass.writes.contains(&TextureRef::Surface))
        .filter_map(|pass| match &pass.kind {
            PassKind::Instanced { instances, .. } => Some(instances),
            _ => None,
        })
        .flat_map(|instances| instances.iter())
        .filter_map(|instance| instance.clip)
        .collect();
    assert_eq!(direct.len(), 3);
    assert!(direct
        .iter()
        .all(|clip| clip.x >= 10.5 && clip.right() <= 910.5));
}

#[test]
fn large_rounded_clips_layer_only_the_corners_their_content_crosses() {
    let commands = [
        PaintCommand::PushRoundedClip {
            rect: rect(10.0, 20.0, 900.0, 700.0),
            radius: 12.0,
        },
        quad_with(rect(10.0, 20.0, 900.0, 40.0), 0.0),
        quad_with(rect(16.0, 690.0, 100.0, 26.0), 0.0),
        PaintCommand::PopClip,
    ];
    let plan = plan_paint(Extent::new(1024, 768), Oklch::TRANSPARENT, &commands).unwrap();
    assert_eq!(validate(&plan), Ok(()));
    assert_eq!(plan.textures.len(), 2);
}

#[test]
fn opaque_groups_draw_directly_without_a_layer() {
    let plan = plan(&[
        PaintCommand::PushOpacity(1.0),
        quad_at(0.0, 0.0),
        quad_at(5.0, 5.0),
        PaintCommand::PopOpacity,
    ]);
    assert!(plan.textures.is_empty());
    assert_eq!(plan.passes.len(), 1);
    assert_eq!(plan.instance_count(), 2);
}

fn fading_card(coverage: Coverage) -> Vec<PaintCommand> {
    vec![
        quad_at(0.0, 0.0),
        PaintCommand::PushOpacity(0.5),
        quad_at(0.0, 0.0),
        PaintCommand::Glyphs(GlyphRun {
            ink: None,
            atlas: TextureHandle(7),
            coverage,
            glyphs: vec![Glyph {
                bounds: rect(2.0, 2.0, 6.0, 6.0),
                texels: rect(0.0, 0.0, 6.0, 6.0),
                color: Oklch::BLACK,
            }]
            .into(),
        }),
        PaintCommand::PopOpacity,
    ]
}

#[test]
fn fading_subpixel_text_draws_over_a_copy_of_its_backdrop() {
    let plan = plan(&fading_card(Coverage::Subpixel));
    assert_eq!(validate(&plan), Ok(()));
    let layer = plan.passes[1].writes[0];
    assert!(matches!(
        plan.passes[1].kind,
        PassKind::Copy {
            source_origin: [0, 0],
            dest_origin: [0, 0],
            ..
        }
    ));
    assert_eq!(plan.passes[1].reads, vec![TextureRef::Surface]);
    assert!(plan.passes[2..]
        .iter()
        .take_while(|pass| pass.writes.contains(&layer))
        .any(|pass| matches!(
            pass.kind,
            PassKind::Glyphs {
                coverage: Coverage::Subpixel,
                ..
            }
        )));
    let PassKind::Images { instances } = &plan.passes.last().unwrap().kind else {
        panic!("composite expected");
    };
    assert_eq!(
        (instances[0].opacity, instances[0].blend),
        (0.5, Blend::Over)
    );
}

#[test]
fn fading_text_only_expands_damage_where_the_layer_blurs_its_backdrop() {
    let mut commands = fading_card(Coverage::Subpixel);
    let glass = rect(4.0, 4.0, 5.0, 5.0);
    commands.insert(
        3,
        PaintCommand::BackdropBlur(BackdropBlur {
            bounds: glass,
            radius: 2.0,
            corner_radius: 0.0,
            mask: None,
        }),
    );
    let plan = plan(&commands);
    let text = rect(2.0, 2.0, 1.0, 1.0);
    assert_eq!(plan.repaint_bounds(text), text);
    assert_eq!(plan.repaint_bounds(rect(6.0, 6.0, 1.0, 1.0)), glass);
}

#[test]
fn fading_grayscale_text_keeps_a_transparent_layer() {
    let plan = plan(&fading_card(Coverage::Text));
    assert!(plan
        .passes
        .iter()
        .all(|pass| !matches!(pass.kind, PassKind::Copy { .. })));
}

fn many_layered_plan(layers: usize) -> aqua_graph::FramePlan {
    let mut commands = Vec::with_capacity(layers * 4);
    for group in 0..layers {
        let x = (group % 40) as f32;
        commands.push(PaintCommand::PushOpacity(0.5));
        commands.push(quad_at(x, 0.0));
        commands.push(quad_at(x + 2.0, 0.0));
        commands.push(PaintCommand::PopOpacity);
    }
    plan(&commands)
}

#[test]
fn validation_catches_errors_past_64_textures() {
    let base = many_layered_plan(80);
    assert_eq!(base.textures.len(), 80);
    assert_eq!(validate(&base), Ok(()));

    // MissingAliasBarrier on a texture past index 64 (strict b.last < a.first).
    let target_tex = base.textures[75].id;
    let first_pass_75 = base
        .passes
        .iter()
        .position(|pass| {
            pass.reads.contains(&TextureRef::Transient(target_tex))
                || pass.writes.contains(&TextureRef::Transient(target_tex))
        })
        .unwrap();
    let mut missing_alias = base.clone();
    missing_alias.passes[first_pass_75]
        .barriers
        .retain(|barrier| !matches!(barrier, Barrier::Alias { after, .. } if *after == target_tex));
    assert_eq!(
        validate(&missing_alias),
        Err(PlanError::MissingAliasBarrier {
            texture: target_tex
        })
    );

    // Exact a.last == b.first boundary: a filter pass reads tex0 (last use) and writes tex1 (first use).
    let mut boundary_blur = plan(&[
        PaintCommand::PushColorMatrix {
            bounds: rect(8.0, 8.0, 20.0, 12.0),
            matrix: ColorMatrix::saturation(0.0),
        },
        quad_at(8.0, 8.0),
        PaintCommand::PopColorMatrix,
    ]);
    assert!(boundary_blur.textures.len() >= 2);
    boundary_blur.textures[1].heap_offset = boundary_blur.textures[0].heap_offset;
    assert_eq!(
        validate(&boundary_blur),
        Err(PlanError::AliasOverlap {
            first: boundary_blur.textures[0].id,
            second: boundary_blur.textures[1].id,
        })
    );

    // AliasOverlap past index 64 via nested layers.
    let mut nested_commands = Vec::new();
    for _ in 0..70 {
        nested_commands.push(PaintCommand::PushOpacity(0.5));
        nested_commands.push(quad());
        nested_commands.push(quad());
        nested_commands.push(PaintCommand::PopOpacity);
    }
    nested_commands.extend([
        PaintCommand::PushOpacity(0.5),
        quad(),
        quad(),
        PaintCommand::PushOpacity(0.5),
        quad(),
        quad(),
        PaintCommand::PopOpacity,
        PaintCommand::PopOpacity,
    ]);
    let nested = plan(&nested_commands);
    assert_eq!(nested.textures.len(), 72);
    assert_eq!(validate(&nested), Ok(()));
    let outer_pos = 70;
    let inner_pos = 71;
    let mut alias_overlap = nested.clone();
    alias_overlap.textures[inner_pos].heap_offset = alias_overlap.textures[outer_pos].heap_offset;
    assert_eq!(
        validate(&alias_overlap),
        Err(PlanError::AliasOverlap {
            first: alias_overlap.textures[outer_pos].id,
            second: alias_overlap.textures[inner_pos].id,
        })
    );

    // AliasOverlap keeps higher priority than MissingAliasBarrier when both are present.
    let mut both = alias_overlap.clone();
    let tex_65 = both.textures[65].id;
    let first_65 = both
        .passes
        .iter()
        .position(|pass| pass.writes.contains(&TextureRef::Transient(tex_65)))
        .unwrap();
    both.passes[first_65]
        .barriers
        .retain(|barrier| !matches!(barrier, Barrier::Alias { after, .. } if *after == tex_65));
    assert_eq!(
        validate(&both),
        Err(PlanError::AliasOverlap {
            first: both.textures[outer_pos].id,
            second: both.textures[inner_pos].id,
        })
    );

    // ReadBeforeWrite past index 64.
    let mut read_before_write = base.clone();
    let composite_pass_75 = first_pass_75 + 1;
    read_before_write
        .passes
        .swap(first_pass_75, composite_pass_75);
    assert_eq!(
        validate(&read_before_write),
        Err(PlanError::ReadBeforeWrite {
            pass: first_pass_75
        })
    );

    // LoadOfUndefined past index 64.
    let mut load_undefined = base.clone();
    load_undefined.passes[first_pass_75].load = LoadOp::Load;
    assert_eq!(
        validate(&load_undefined),
        Err(PlanError::LoadOfUndefined {
            pass: first_pass_75
        })
    );

    // BarrierMismatch past index 64.
    let mut barrier_mismatch = base.clone();
    for barrier in &mut barrier_mismatch.passes[first_pass_75].barriers {
        if let Barrier::Transition { from, .. } = barrier {
            *from = ResourceState::Present;
            break;
        }
    }
    assert_eq!(
        validate(&barrier_mismatch),
        Err(PlanError::BarrierMismatch {
            pass: first_pass_75
        })
    );

    // MissingBarrier past index 64.
    let mut missing_barrier = base.clone();
    missing_barrier.passes[composite_pass_75]
        .barriers
        .retain(|barrier| {
            !matches!(
                barrier,
                Barrier::Transition { resource, .. } if *resource == TextureRef::Transient(target_tex)
            )
        });
    assert_eq!(
        validate(&missing_barrier),
        Err(PlanError::MissingBarrier {
            pass: composite_pass_75
        })
    );
}

#[test]
fn validation_handles_sparse_duplicate_and_zero_byte_transients() {
    // Sparse TransientId values in a manually modified plan.
    let mut sparse = plan(&layered());
    let sparse_id = aqua_graph::TransientId(10_000);
    sparse.textures[0].id = sparse_id;
    for pass in &mut sparse.passes {
        for reference in pass.reads.iter_mut().chain(&mut pass.writes) {
            if matches!(reference, TextureRef::Transient(_)) {
                *reference = TextureRef::Transient(sparse_id);
            }
        }
        if let PassKind::Images { instances } = &mut pass.kind {
            for image in instances {
                if matches!(image.source, TextureRef::Transient(_)) {
                    image.source = TextureRef::Transient(sparse_id);
                }
            }
        }
        for barrier in &mut pass.barriers {
            match barrier {
                Barrier::Transition {
                    resource: TextureRef::Transient(id),
                    ..
                } => *id = sparse_id,
                Barrier::Alias { before, after } => {
                    *before = sparse_id;
                    *after = sparse_id;
                }
                _ => {}
            }
        }
    }
    assert_eq!(validate(&sparse), Ok(()));

    // Duplicate TransientId entries on overlapping heap ranges are rejected as AliasOverlap.
    let mut dup_overlap = sparse.clone();
    let duplicate = dup_overlap.textures[0];
    dup_overlap.textures.push(duplicate);
    assert_eq!(
        validate(&dup_overlap),
        Err(PlanError::AliasOverlap {
            first: sparse_id,
            second: sparse_id,
        })
    );

    // Zero-byte texture sharing a heap offset with a live texture does not trigger AliasOverlap.
    let mut zero_byte = sparse.clone();
    let mut empty = zero_byte.textures[0];
    empty.extent = Extent::new(0, 0);
    zero_byte.textures.push(empty);
    assert_eq!(validate(&zero_byte), Ok(()));
}

#[test]
fn descending_heap_offsets_detect_reuse_of_an_older_range() {
    let mut plan = many_layered_plan(257);
    let mut offset = 0;
    for texture in plan.textures.iter_mut().rev() {
        texture.heap_offset = offset;
        offset += texture.bytes().next_multiple_of(256);
    }
    plan.heap_bytes = offset;
    for pass in &mut plan.passes {
        pass.barriers
            .retain(|barrier| !matches!(barrier, Barrier::Alias { .. }));
    }
    assert_eq!(validate(&plan), Ok(()));
    plan.textures[256].heap_offset = plan.textures[17].heap_offset;
    assert_eq!(
        validate(&plan),
        Err(PlanError::MissingAliasBarrier {
            texture: plan.textures[256].id
        })
    );
}

#[test]
fn a_mask_reads_only_the_tiles_its_content_crosses() {
    let tile = |index: u16| {
        let bounds = rect(f32::from(index) * 20.0, 0.0, 20.0, 64.0);
        BlurMask {
            source: TextureHandle(u32::from(index)),
            bounds,
            texels: bounds,
        }
    };
    let plan = plan(&[
        clip(0.0, 64.0),
        PaintCommand::PushMask {
            bounds: rect(0.0, 0.0, 60.0, 64.0),
            tiles: (0..3).map(tile).collect(),
        },
        quad_at(15.0, 0.0),
        PaintCommand::PopClip,
        PaintCommand::PopClip,
    ]);
    assert_eq!(validate(&plan), Ok(()));
    let composite = plan.passes.last().expect("the masked layer is drawn");
    assert_eq!(
        composite.reads[1..],
        [0, 1].map(|index| TextureRef::Persistent(TextureHandle(index)))
    );
}
