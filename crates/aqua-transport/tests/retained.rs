#[path = "../src/retained.rs"]
mod retained;

use aqua_core::scene::TextGradient;
use aqua_core::{Oklch, Rect, Transform2D};
use aqua_graph::{
    plan_paint_with, Coverage, CustomPassSpec, Extent, Glyph, GlyphRun, Linear2, PaintCommand,
    PlanLimits, Quad, SlugInstance, SlugRun, TextInk, TextureHandle, ToneCurve,
};
use retained::{fingerprint_commands, RetainedPlan};

fn block(x: f32) -> PaintCommand {
    PaintCommand::Quad(Quad {
        bounds: Rect {
            x,
            y: 0.0,
            w: 20.0,
            h: 20.0,
        },
        radius: 3.0,
        border_width: 0.0,
        fill: Oklch::new(0.6, 0.1, 40.0),
        border_color: Oklch::TRANSPARENT,
    })
}

fn shader(time: f32) -> Vec<PaintCommand> {
    let bounds = Rect {
        x: 10.0,
        y: 10.0,
        w: 24.0,
        h: 24.0,
    };
    vec![
        PaintCommand::PushCustomEffect {
            bounds,
            spec: CustomPassSpec {
                isolate_backdrop: false,
                reference: None,
                name: "retained.test".into(),
                compiled: None,
                hlsl: "float4 main() : SV_Target { return 1.0; }".into(),
                entry: "main".into(),
                bounds,
                params: vec![time, 0.0, 0.0, 0.0],
            },
        },
        PaintCommand::PopCustomEffect,
    ]
}

fn store(cache: &mut RetainedPlan, commands: &[PaintCommand]) {
    let plan = plan_paint_with(
        Extent::new(64, 64),
        Oklch::BLACK,
        commands,
        PlanLimits::default(),
    )
    .unwrap();
    cache.store(
        fingerprint_commands(commands, None),
        plan,
        PlanLimits::default(),
    );
}

fn reuse<'a>(
    cache: &'a mut RetainedPlan,
    commands: &[PaintCommand],
) -> Option<&'a aqua_graph::FramePlan> {
    cache.reuse(
        Extent::new(64, 64),
        Oklch::BLACK,
        ToneCurve::default(),
        PlanLimits::default(),
        &fingerprint_commands(commands, None),
    )
}

#[test]
fn repeated_frames_reuse_the_same_plan_allocation_and_geometry_changes_invalidate_it() {
    let commands = [block(0.0), block(30.0)];
    let mut cache = RetainedPlan::default();
    store(&mut cache, &commands);
    let pointer = cache.get().unwrap().passes.as_ptr();
    for _ in 0..100 {
        assert_eq!(
            reuse(&mut cache, &commands).unwrap().passes.as_ptr(),
            pointer
        );
    }
    assert!(reuse(&mut cache, &[block(1.0), block(30.0)]).is_none());
    assert!(reuse(&mut cache, &[block(0.0)]).is_none());
    cache.clear();
    assert!(reuse(&mut cache, &commands).is_none());
}

#[test]
fn changing_only_shader_uniforms_matches_a_fresh_plan_at_each_time() {
    let mut commands = vec![block(0.0)];
    commands.extend(shader(0.0));
    let mut cache = RetainedPlan::default();
    store(&mut cache, &commands);
    let pointer = cache.get().unwrap().passes.as_ptr();
    for time in [0.01, 0.5, 100.0, 1_000_000.0] {
        let mut commands = vec![block(0.0)];
        commands.extend(shader(time));
        let expected = plan_paint_with(
            Extent::new(64, 64),
            Oklch::BLACK,
            &commands,
            PlanLimits::default(),
        )
        .unwrap();
        let actual = reuse(&mut cache, &commands).unwrap();
        assert_eq!(actual, &expected);
        assert_eq!(actual.passes.as_ptr(), pointer);
    }
}

#[test]
fn ambiguous_duplicate_programs_and_changed_shader_contracts_are_replanned() {
    let mut commands = shader(0.0);
    commands.extend(shader(0.0));
    let mut cache = RetainedPlan::default();
    store(&mut cache, &commands);
    assert!(reuse(&mut cache, &commands).is_some());
    commands.splice(0..2, shader(1.0));
    assert!(reuse(&mut cache, &commands).is_none());

    store(&mut cache, &shader(0.0));
    let mut changed = shader(1.0);
    let PaintCommand::PushCustomEffect { spec, .. } = &mut changed[0] else {
        unreachable!()
    };
    spec.hlsl.push('\n');
    assert!(reuse(&mut cache, &changed).is_none());

    store(&mut cache, &shader(0.0));
    let mut isolated = shader(0.0);
    let PaintCommand::PushCustomEffect { spec, .. } = &mut isolated[0] else {
        unreachable!()
    };
    spec.isolate_backdrop = true;
    assert!(reuse(&mut cache, &isolated).is_none());
}

#[test]
fn resizing_theme_text_tone_and_backend_limits_invalidate_retained_plans() {
    let commands = [block(0.0)];
    let mut cache = RetainedPlan::default();
    store(&mut cache, &commands);
    let extent = Extent::new(64, 64);
    let limits = PlanLimits::default();
    for (extent, clear, tone, limits) in [
        (
            Extent::new(128, 64),
            Oklch::BLACK,
            ToneCurve::default(),
            limits,
        ),
        (
            extent,
            Oklch::new(0.4, 0.0, 0.0),
            ToneCurve::default(),
            limits,
        ),
        (extent, Oklch::BLACK, ToneCurve::EXACT, limits),
        (
            extent,
            Oklch::BLACK,
            ToneCurve::default(),
            PlanLimits {
                bindless: !limits.bindless,
                ..limits
            },
        ),
    ] {
        assert!(cache
            .reuse(
                extent,
                clear,
                tone,
                limits,
                &fingerprint_commands(&commands, None)
            )
            .is_none());
    }
}

#[test]
fn a_retained_plan_is_handed_out_for_in_place_updates_only_for_its_own_target() {
    let mut cache = RetainedPlan::default();
    let extent = Extent::new(64, 64);
    let limits = PlanLimits::default();
    assert!(cache.get_mut(extent, Oklch::BLACK, limits).is_none());
    store(&mut cache, &[block(0.0)]);
    assert!(cache
        .get_mut(Extent::new(128, 64), Oklch::BLACK, limits)
        .is_none());
    assert!(cache
        .get_mut(extent, Oklch::new(0.4, 0.0, 0.0), limits)
        .is_none());
    assert!(cache
        .get_mut(
            extent,
            Oklch::BLACK,
            PlanLimits {
                bindless: !limits.bindless,
                ..limits
            },
        )
        .is_none());
    assert!(cache.get_mut(extent, Oklch::BLACK, limits).is_some());
}

#[test]
fn oversized_scenes_do_not_qualify_for_retention() {
    let commands: Vec<_> = (0..4097).map(|_| block(0.0)).collect();
    let mut cache = RetainedPlan::default();
    store(&mut cache, &commands);
    assert!(!cache.bounded());
}

fn ink(end: Oklch) -> TextInk {
    TextInk::new(
        TextGradient::Linear {
            start: [0.0, 0.0],
            end: [1.0, 0.0],
            colors: [Oklch::new(0.7, 0.1, 30.0), end],
        },
        Rect {
            x: 4.0,
            y: 4.0,
            w: 40.0,
            h: 12.0,
        },
        Transform2D::IDENTITY,
    )
    .unwrap()
}

fn inked_text(end: Oklch) -> Vec<PaintCommand> {
    let bounds = Rect {
        x: 4.0,
        y: 4.0,
        w: 10.0,
        h: 12.0,
    };
    vec![
        PaintCommand::Glyphs(GlyphRun {
            ink: Some(ink(end)),
            atlas: TextureHandle(1),
            coverage: Coverage::Text,
            glyphs: vec![Glyph {
                bounds,
                texels: bounds,
                color: Oklch::WHITE,
            }]
            .into(),
        }),
        PaintCommand::Slug(SlugRun {
            ink: Some(ink(end)),
            store: TextureHandle(2),
            glyphs: vec![SlugInstance {
                origin: [20.0, 16.0],
                linear: Linear2::IDENTITY,
                glyph: 3,
                em_bounds: [0.0, -10.0, 8.0, 0.0],
                color: Oklch::WHITE,
                clip: None,
                opacity: 1.0,
            }]
            .into(),
            shimmer: None,
        }),
    ]
}

#[test]
fn changing_only_the_text_gradient_replans_glyph_and_slug_runs() {
    let mut cache = RetainedPlan::default();
    store(&mut cache, &inked_text(Oklch::new(0.5, 0.2, 260.0)));
    let recolored = inked_text(Oklch::new(0.6, 0.2, 140.0));
    let expected = plan_paint_with(
        Extent::new(64, 64),
        Oklch::BLACK,
        &recolored,
        PlanLimits::default(),
    )
    .unwrap();
    assert!(reuse(&mut cache, &recolored).is_none_or(|plan| plan == &expected));
}

#[test]
fn a_transformed_shader_updates_uniforms_but_rebuilds_for_a_different_angle() {
    let transformed = |angle, time| {
        [PaintCommand::Transformed {
            transform: aqua_core::Transform2D::rotate_about(
                aqua_core::Point::new(22.0, 22.0),
                angle,
            ),
            commands: shader(time),
        }]
    };
    let mut cache = RetainedPlan::default();
    store(&mut cache, &transformed(0.4, 0.0));
    let next = transformed(0.4, 1.0);
    let updated = reuse(&mut cache, &next).unwrap();
    let fresh = plan_paint_with(
        Extent::new(64, 64),
        Oklch::BLACK,
        &next,
        PlanLimits::default(),
    )
    .unwrap();
    assert_eq!(updated, &fresh);
    assert!(reuse(&mut cache, &transformed(-0.4, 1.0)).is_none());
}

#[test]
fn nested_effects_patch_the_inner_shader_before_its_rotated_parent() {
    let nested = |outer, inner| {
        let mut commands = shader(outer);
        let mut source = shader(inner);
        let PaintCommand::PushCustomEffect { spec, .. } = &mut source[0] else {
            unreachable!()
        };
        spec.name = "retained.inner".into();
        commands.splice(1..1, source);
        [PaintCommand::Transformed {
            transform: aqua_core::Transform2D::rotate_about(aqua_core::Point::new(22.0, 22.0), 0.4),
            commands,
        }]
    };
    let mut cache = RetainedPlan::default();
    store(&mut cache, &nested(0.0, 0.0));
    for commands in [nested(0.0, 1.0), nested(2.0, 1.0)] {
        let updated = reuse(&mut cache, &commands).unwrap();
        let fresh = plan_paint_with(
            Extent::new(64, 64),
            Oklch::BLACK,
            &commands,
            PlanLimits::default(),
        )
        .unwrap();
        assert_eq!(updated, &fresh);
    }
}
