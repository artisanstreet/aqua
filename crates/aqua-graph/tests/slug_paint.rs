use aqua_core::geometry::Rect;
use aqua_core::Oklch;
use aqua_graph::{
    plan_paint, validate, Extent, Linear2, PaintCommand, PassKind, PlanError, Quad, Shadow,
    ShadowCast, SlugInstance, SlugRun, SlugShimmer, TextureHandle, TextureRef,
};

const STORE: TextureHandle = TextureHandle(9);
const EXTENT: Extent = Extent::new(120, 80);

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

fn quad(bounds: Rect) -> Quad {
    Quad {
        bounds,
        radius: 0.0,
        border_width: 0.0,
        fill: Oklch::WHITE,
        border_color: Oklch::TRANSPARENT,
    }
}

fn glyph(origin: [f32; 2]) -> SlugInstance {
    SlugInstance {
        origin,
        linear: Linear2::scale(20.0, -20.0),
        glyph: 0,
        em_bounds: [0.0, 0.0, 1.0, 1.0],
        color: Oklch::WHITE,
        clip: None,
        opacity: 1.0,
    }
}

#[test]
fn only_quads_and_images_take_a_linear_transform() {
    let shadow = PaintCommand::Shadow(Shadow {
        bounds: rect(10.0, 10.0, 20.0, 20.0),
        radius: 0.0,
        offset: [0.0, 0.0],
        sigma: 2.0,
        spread: 0.0,
        color: Oklch::BLACK,
        cast: ShadowCast::Whole,
    });
    let commands = [PaintCommand::Linear {
        linear: Linear2::rotation(0.3),
        leaf: Box::new(shadow),
    }];
    assert_eq!(
        plan_paint(EXTENT, Oklch::TRANSPARENT, &commands).unwrap_err(),
        PlanError::NotTransformable
    );
}

#[test]
fn rotated_quads_are_culled_by_their_rotated_footprint() {
    let off_corner = |angle: f32| {
        let commands = [PaintCommand::Linear {
            linear: Linear2::rotation(angle),
            leaf: Box::new(PaintCommand::Quad(quad(rect(125.0, 30.0, 40.0, 4.0)))),
        }];
        plan_paint(EXTENT, Oklch::TRANSPARENT, &commands).unwrap()
    };
    let flat = off_corner(0.0);
    assert_eq!(flat.instance_count(), 0);
    let swung = plan_paint(
        EXTENT,
        Oklch::TRANSPARENT,
        &[PaintCommand::Linear {
            linear: Linear2::rotation(std::f32::consts::FRAC_PI_2),
            leaf: Box::new(PaintCommand::Quad(quad(rect(80.0, 30.0, 80.0, 4.0)))),
        }],
    )
    .unwrap();
    assert_eq!(swung.instance_count(), 1);
    validate(&swung).unwrap();
}

#[test]
fn consecutive_slug_runs_merge_into_one_pass_reading_the_store() {
    let commands = [
        PaintCommand::Slug(SlugRun {
            ink: None,
            store: STORE,
            shimmer: None,
            glyphs: vec![glyph([10.0, 40.0]), glyph([40.0, 40.0])].into(),
        }),
        PaintCommand::Slug(SlugRun {
            ink: None,
            store: STORE,
            shimmer: None,
            glyphs: vec![glyph([70.0, 40.0])].into(),
        }),
    ];
    let plan = plan_paint(EXTENT, Oklch::TRANSPARENT, &commands).unwrap();
    validate(&plan).unwrap();
    let slugs: Vec<_> = plan
        .passes
        .iter()
        .filter(|pass| matches!(pass.kind, PassKind::Slug { .. }))
        .collect();
    assert_eq!(slugs.len(), 1);
    assert_eq!(slugs[0].reads, vec![TextureRef::Persistent(STORE)]);
    assert_eq!(slugs[0].kind.draw_count(), 3);
}

fn slug_instances(plan: &aqua_graph::FramePlan) -> Vec<SlugInstance> {
    plan.passes
        .iter()
        .flat_map(|pass| match &pass.kind {
            PassKind::Slug { instances, .. } => instances.clone(),
            _ => Vec::new(),
        })
        .collect()
}

#[test]
fn disjoint_children_fold_the_group_opacity_into_the_glyphs() {
    let commands = [
        PaintCommand::PushOpacity(0.5),
        PaintCommand::Quad(quad(rect(2.0, 2.0, 10.0, 10.0))),
        PaintCommand::Slug(SlugRun {
            ink: None,
            store: STORE,
            shimmer: None,
            glyphs: vec![glyph([60.0, 60.0])].into(),
        }),
        PaintCommand::PopOpacity,
    ];
    let plan = plan_paint(EXTENT, Oklch::TRANSPARENT, &commands).unwrap();
    validate(&plan).unwrap();
    let instances = slug_instances(&plan);
    assert_eq!(instances.len(), 1);
    assert!((instances[0].opacity - 0.5).abs() < 1.0e-6);
    assert_eq!(instances[0].origin, [60.0, 60.0]);
}

#[test]
fn overlapping_children_draw_into_a_layer_with_local_origins() {
    let commands = [
        PaintCommand::PushOpacity(0.5),
        PaintCommand::Quad(quad(rect(30.0, 20.0, 20.0, 20.0))),
        PaintCommand::Slug(SlugRun {
            ink: aqua_graph::TextInk::new(
                aqua_core::scene::TextGradient::Linear {
                    start: [0.0, 0.0],
                    end: [1.0, 0.0],
                    colors: [Oklch::TRANSPARENT, Oklch::from_hex("#ffffff").unwrap()],
                },
                rect(15.0, 10.0, 6.0, 10.0),
                aqua_core::Transform2D::scale(2.0, 2.0),
            ),
            store: STORE,
            shimmer: None,
            glyphs: vec![glyph([36.0, 36.0])].into(),
        }),
        PaintCommand::PopOpacity,
    ];
    let plan = plan_paint(EXTENT, Oklch::TRANSPARENT, &commands).unwrap();
    validate(&plan).unwrap();
    let instances = slug_instances(&plan);
    assert_eq!(instances.len(), 1);
    assert_eq!(instances[0].opacity, 1.0);
    assert_eq!(instances[0].origin, [6.0, 21.0]);
    let ink = plan
        .passes
        .iter()
        .find_map(|pass| match &pass.kind {
            PassKind::Slug { ink, .. } => *ink,
            _ => None,
        })
        .unwrap();
    let [x, y] = instances[0].origin;
    assert_eq!(ink.sample(x, y, 1.0)[3], 0.5);
}

fn sweep(key: u64, origin_x: f32) -> SlugShimmer {
    SlugShimmer {
        key,
        target: [1.0, 1.0, 1.0],
        origin_x,
        inv_width: 1.0 / 40.0,
        width: 0.3,
        phase: 0.25,
        delay_secs: 0.0,
        duration_secs: 2.0,
    }
}

fn shimmers(plan: &aqua_graph::FramePlan) -> Vec<Option<SlugShimmer>> {
    plan.passes
        .iter()
        .filter_map(|pass| match &pass.kind {
            PassKind::Slug { shimmer, .. } => Some(*shimmer),
            _ => None,
        })
        .collect()
}

#[test]
fn slug_runs_with_different_shimmers_draw_in_separate_passes() {
    let run = |origin: [f32; 2], shimmer| {
        PaintCommand::Slug(SlugRun {
            ink: None,
            store: STORE,
            shimmer,
            glyphs: vec![glyph(origin)].into(),
        })
    };
    let commands = [
        run([10.0, 40.0], None),
        run([40.0, 40.0], Some(sweep(1, 40.0))),
        run([70.0, 40.0], Some(sweep(1, 40.0))),
        run([90.0, 40.0], Some(sweep(2, 90.0))),
    ];
    let plan = plan_paint(EXTENT, Oklch::TRANSPARENT, &commands).unwrap();
    validate(&plan).unwrap();
    assert_eq!(
        shimmers(&plan),
        vec![None, Some(sweep(1, 40.0)), Some(sweep(2, 90.0))]
    );
}

#[test]
fn a_shimmer_drawn_into_a_layer_sweeps_from_the_layer_origin() {
    let commands = [
        PaintCommand::PushOpacity(0.5),
        PaintCommand::Quad(quad(rect(30.0, 20.0, 20.0, 20.0))),
        PaintCommand::Slug(SlugRun {
            ink: None,
            store: STORE,
            shimmer: Some(sweep(1, 36.0)),
            glyphs: vec![glyph([36.0, 36.0])].into(),
        }),
        PaintCommand::PopOpacity,
    ];
    let plan = plan_paint(EXTENT, Oklch::TRANSPARENT, &commands).unwrap();
    validate(&plan).unwrap();
    let origin = slug_instances(&plan)[0].origin[0];
    assert_eq!(shimmers(&plan), vec![Some(sweep(1, origin))]);
}
