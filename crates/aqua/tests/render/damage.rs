use aqua::render::damage::{DamagePlanner, LastLowering, Plan};
use aqua_core::geometry::Transform2D;
use aqua_core::{DisplayItem, NodeId, Oklch, Rect, Size};
use aqua_scene::Scene;
use aqua_text::SharedRuns;
use aqua_transport::LayerKey;

const SIZE: Size = Size { w: 400.0, h: 300.0 };

#[test]
fn a_repaint_over_a_backdrop_blur_draws_what_the_blur_samples_around_it() {
    let mut scene = Scene::new();
    let runs = SharedRuns::new();
    let mut planner = DamagePlanner::new();
    scene.insert(DisplayItem::BackdropBlur {
        bounds: Rect {
            x: 40.0,
            y: 0.0,
            w: 360.0,
            h: 300.0,
        },
        radius: 4.0,
    });
    planner.plan(&scene, &runs, SIZE, 1.5, LastLowering::SETTLED);
    planner.commit();
    let shown = Rect {
        x: 300.0,
        y: 200.0,
        w: 60.0,
        h: 30.0,
    };
    let repaint = planner.repaint(shown);
    let margin = aqua_graph::blur::reach(6.0);
    assert_eq!(planner.repaint_bounds(shown), shown);
    assert_eq!(repaint.shown, shown);
    assert_eq!(repaint.drawn, shown.inflate(margin));
    let beside = Rect {
        x: 10.0,
        y: 10.0,
        w: 20.0,
        h: 20.0,
    };
    assert_eq!(
        planner.repaint(beside),
        aqua_graph::Repaint::exactly(beside)
    );
}

#[test]
fn a_backdrop_inside_a_rounded_clip_redraws_only_what_the_blur_samples() {
    let mut scene = Scene::new();
    let runs = SharedRuns::new();
    let mut planner = DamagePlanner::new();
    let clip = Rect {
        x: 40.0,
        y: 40.0,
        w: 300.0,
        h: 220.0,
    };
    scene.insert(DisplayItem::PushClip {
        bounds: clip,
        radius: 12.0,
    });
    scene.insert(DisplayItem::BackdropBlur {
        bounds: Rect {
            x: 160.0,
            y: 120.0,
            w: 20.0,
            h: 20.0,
        },
        radius: 2.0,
    });
    scene.insert(DisplayItem::PopClip);
    planner.plan(&scene, &runs, SIZE, 1.0, LastLowering::SETTLED);
    planner.commit();
    let beside = Rect {
        x: 60.0,
        y: 60.0,
        w: 5.0,
        h: 5.0,
    };
    assert_eq!(planner.repaint_bounds(beside), beside);
    assert_eq!(
        planner.repaint(beside),
        aqua_graph::Repaint::exactly(beside)
    );
    let over = Rect {
        x: 165.0,
        y: 125.0,
        w: 5.0,
        h: 5.0,
    };
    let repaint = planner.repaint(over);
    assert_eq!(repaint.shown, over);
    assert_eq!(repaint.drawn, over.inflate(aqua_graph::blur::reach(2.0)));
}

#[test]
fn a_rounded_glass_inside_a_rounded_clip_widens_damage_only_as_far_as_it_samples() {
    let mut scene = Scene::new();
    let runs = SharedRuns::new();
    let mut planner = DamagePlanner::new();
    let glass = Rect {
        x: 160.0,
        y: 120.0,
        w: 40.0,
        h: 30.0,
    };
    scene.insert(DisplayItem::PushRoundedClip {
        bounds: Rect {
            x: 20.0,
            y: 20.0,
            w: 360.0,
            h: 260.0,
        },
        corners: aqua_core::geometry::CornerRadii::uniform(16.0),
    });
    scene.insert(DisplayItem::BackdropBlurRounded {
        bounds: glass,
        radius: 2.0,
        corners: aqua_core::geometry::CornerRadii::uniform(6.0),
    });
    scene.insert(DisplayItem::PopClip);
    planner.plan(&scene, &runs, SIZE, 1.0, LastLowering::SETTLED);
    planner.commit();
    let touching = Rect {
        x: 170.0,
        y: 125.0,
        w: 4.0,
        h: 4.0,
    };
    let expanded = planner.repaint_bounds(touching);
    let sampled = glass.inflate(2.0 + aqua_graph::blur::reach(2.0));
    assert!(
        expanded.x >= sampled.x - 1.0
            && expanded.right() <= sampled.right() + 1.0
            && expanded.bottom() <= sampled.bottom() + 1.0,
        "{expanded:?}"
    );
    assert!(
        expanded.x <= glass.x && expanded.right() >= glass.right(),
        "{expanded:?}"
    );
    let far = Rect {
        x: 40.0,
        y: 40.0,
        w: 4.0,
        h: 4.0,
    };
    assert_eq!(planner.repaint_bounds(far), far);
}

#[test]
fn separate_changes_beside_a_glass_do_not_redraw_it_through_their_union() {
    let mut rig = rig();
    rig.scene.insert(DisplayItem::BackdropBlurRounded {
        bounds: Rect {
            x: 150.0,
            y: 120.0,
            w: 100.0,
            h: 60.0,
        },
        radius: 6.0,
        corners: aqua_core::geometry::CornerRadii::uniform(8.0),
    });
    let left = rig.scene.insert(block(20.0, 140.0));
    let right = rig.scene.insert(block(340.0, 140.0));
    settle(&mut rig, 1.0);
    rig.scene.update(left, block(21.0, 140.0));
    rig.scene.update(right, block(341.0, 140.0));
    let plan = settle(&mut rig, 1.0);
    assert!(untouched(regions(&plan), 200.0, 150.0), "{plan:?}");
}

#[test]
fn scrolling_a_clipped_list_damages_only_its_viewport() {
    let mut rig = rig();
    let viewport = Rect {
        x: 20.0,
        y: 100.0,
        w: 160.0,
        h: 120.0,
    };
    rig.scene.insert(DisplayItem::PushClip {
        bounds: viewport,
        radius: 0.0,
    });
    let scroll = rig
        .scene
        .insert(DisplayItem::PushTransform(Transform2D::translate(0.0, 0.0)));
    for row in 0..400 {
        rig.scene.insert(block(30.0, 100.0 + row as f32 * 24.0));
    }
    rig.scene.insert(DisplayItem::PopTransform);
    rig.scene.insert(DisplayItem::PopClip);
    settle(&mut rig, 1.0);
    rig.scene.update(
        scroll,
        DisplayItem::PushTransform(Transform2D::translate(0.0, -36.0)),
    );
    let plan = settle(&mut rig, 1.0);
    let bound = regions(&plan).iter().copied().reduce(Rect::union).unwrap();
    assert!(
        bound.y >= viewport.y - 2.0 && bound.bottom() <= viewport.bottom() + 2.0,
        "{plan:?}"
    );
}

fn block(x: f32, y: f32) -> DisplayItem {
    DisplayItem::Rect {
        bounds: Rect {
            x,
            y,
            w: 20.0,
            h: 20.0,
        },
        radius: 0.0,
        fill: Oklch::from_hex("#336699").unwrap(),
        border_width: 0.0,
        border_color: Oklch::TRANSPARENT,
        shadow: None,
    }
}

struct Rig {
    scene: Scene,
    runs: SharedRuns,
    planner: DamagePlanner,
    blocks: Vec<NodeId>,
}

fn rig() -> Rig {
    let mut scene = Scene::new();
    let blocks = (0..6)
        .map(|i| scene.insert(block(i as f32 * 60.0, 40.0)))
        .collect();
    Rig {
        scene,
        runs: SharedRuns::new(),
        planner: DamagePlanner::new(),
        blocks,
    }
}

fn settle(rig: &mut Rig, scale: f32) -> Plan {
    let plan = rig
        .planner
        .plan(&rig.scene, &rig.runs, SIZE, scale, LastLowering::SETTLED);
    rig.planner.commit();
    plan
}

fn covers(plan: &Plan, target: Rect) -> bool {
    match plan {
        Plan::Full => false,
        Plan::Regions(regions) => regions.iter().any(|r| {
            r.x <= target.x
                && r.y <= target.y
                && r.right() >= target.right()
                && r.bottom() >= target.bottom()
        }),
    }
}

#[test]
fn the_first_frame_is_full() {
    let mut rig = rig();
    assert_eq!(settle(&mut rig, 1.0), Plan::Full);
}

#[test]
fn one_changed_item_damages_only_its_old_and_new_footprint() {
    let mut rig = rig();
    settle(&mut rig, 1.0);
    rig.scene.update(rig.blocks[2], block(130.0, 90.0));
    let plan = settle(&mut rig, 1.0);
    let Plan::Regions(regions) = &plan else {
        panic!("expected partial damage, got {plan:?}");
    };
    assert!(regions.len() <= 2);
    assert!(covers(
        &plan,
        Rect {
            x: 120.0,
            y: 40.0,
            w: 20.0,
            h: 20.0
        }
    ));
    assert!(covers(
        &plan,
        Rect {
            x: 130.0,
            y: 90.0,
            w: 20.0,
            h: 20.0
        }
    ));
    let area: f32 = regions.iter().map(|r| r.w * r.h).sum();
    assert!(area < 0.1 * SIZE.w * SIZE.h);
}

#[test]
fn damage_is_in_physical_pixels() {
    let mut rig = rig();
    settle(&mut rig, 2.0);
    rig.scene.update(rig.blocks[0], block(0.0, 100.0));
    let plan = settle(&mut rig, 2.0);
    assert!(covers(
        &plan,
        Rect {
            x: 0.0,
            y: 200.0,
            w: 40.0,
            h: 40.0
        }
    ));
}

#[test]
fn an_unchanged_scene_damages_a_single_pixel() {
    let mut rig = rig();
    settle(&mut rig, 1.0);
    match settle(&mut rig, 1.0) {
        Plan::Regions(regions) => assert_eq!(regions.len(), 1),
        Plan::Full => panic!("unchanged scene should not repaint everything"),
    }
}

#[test]
fn a_viewport_change_repaints_everything() {
    let mut rig = rig();
    settle(&mut rig, 1.0);
    assert_eq!(settle(&mut rig, 1.25), Plan::Full);
}

#[test]
fn an_invalidated_planner_repaints_everything_once() {
    let mut rig = rig();
    settle(&mut rig, 1.0);
    rig.planner.invalidate();
    assert_eq!(settle(&mut rig, 1.0), Plan::Full);
    assert!(matches!(settle(&mut rig, 1.0), Plan::Regions(_)));
}

#[test]
fn an_uncommitted_frame_does_not_advance_the_baseline() {
    let mut rig = rig();
    settle(&mut rig, 1.0);
    rig.scene.update(rig.blocks[1], block(70.0, 140.0));
    let lost = rig
        .planner
        .plan(&rig.scene, &rig.runs, SIZE, 1.0, LastLowering::SETTLED);
    assert!(matches!(lost, Plan::Regions(_)));
    rig.planner.invalidate();
    assert_eq!(settle(&mut rig, 1.0), Plan::Full);
}

#[test]
fn moving_a_group_damages_both_extents() {
    let mut scene = Scene::new();
    let push = scene.insert(DisplayItem::PushTransform(Transform2D::translate(0.0, 0.0)));
    scene.insert(block(10.0, 10.0));
    scene.insert(block(60.0, 10.0));
    scene.insert(DisplayItem::PopTransform);
    scene.insert(block(300.0, 200.0));
    let runs = SharedRuns::new();
    let mut planner = DamagePlanner::new();
    planner.plan(&scene, &runs, SIZE, 1.0, LastLowering::SETTLED);
    planner.commit();
    scene.update(
        push,
        DisplayItem::PushTransform(Transform2D::translate(0.0, 100.0)),
    );
    let plan = planner.plan(&scene, &runs, SIZE, 1.0, LastLowering::SETTLED);
    assert!(covers(
        &plan,
        Rect {
            x: 10.0,
            y: 10.0,
            w: 70.0,
            h: 20.0
        }
    ));
    assert!(covers(
        &plan,
        Rect {
            x: 10.0,
            y: 110.0,
            w: 70.0,
            h: 20.0
        }
    ));
    let Plan::Regions(regions) = plan else {
        panic!("group move should stay partial");
    };
    assert!(regions
        .iter()
        .all(|r| !(r.x < 300.0 && r.right() > 300.0 && r.y < 200.0 && r.bottom() > 200.0)));
}

fn blur_at(x: f32, y: f32) -> DisplayItem {
    DisplayItem::BackdropBlur {
        bounds: Rect {
            x,
            y,
            w: 50.0,
            h: 50.0,
        },
        radius: 8.0,
    }
}

#[test]
fn damage_that_reaches_a_backdrop_blur_widens_to_the_whole_blur_zone() {
    let mut rig = rig();
    rig.scene.insert(blur_at(200.0, 200.0));
    settle(&mut rig, 1.0);
    rig.scene.update(rig.blocks[0], block(200.0, 190.0));
    let plan = settle(&mut rig, 1.0);
    assert!(matches!(plan, Plan::Regions(_)), "{plan:?}");
    assert!(covers(
        &plan,
        Rect {
            x: 200.0 - 2.0,
            y: 200.0 - 2.0,
            w: 50.0 + 4.0,
            h: 50.0 + 4.0
        }
    ));
}

#[test]
fn damage_just_outside_a_backdrop_blur_leaves_the_glass_alone() {
    let mut rig = rig();
    rig.scene.insert(blur_at(200.0, 200.0));
    settle(&mut rig, 1.0);
    rig.scene.update(rig.blocks[0], block(210.0, 170.0));
    let plan = settle(&mut rig, 1.0);
    assert!(untouched(regions(&plan), 225.0, 230.0), "{plan:?}");
}

#[test]
fn damage_far_from_a_backdrop_blur_stays_partial() {
    let mut rig = rig();
    rig.scene.insert(blur_at(200.0, 200.0));
    settle(&mut rig, 1.0);
    rig.scene.update(rig.blocks[0], block(0.0, 100.0));
    assert!(matches!(settle(&mut rig, 1.0), Plan::Regions(_)));
}

fn pulse() -> DisplayItem {
    DisplayItem::PushQuadPulse(aqua_core::scene::QuadPulse {
        start_ms: 0,
        period_ms: 1600,
        min_opacity: 0.4,
    })
}

fn quad(x: f32, y: f32) -> DisplayItem {
    DisplayItem::Quad {
        bounds: Rect {
            x,
            y,
            w: 30.0,
            h: 30.0,
        },
        corners: Default::default(),
        fill: Oklch::from_hex("#ff8800").unwrap(),
        border_widths: Default::default(),
        border_color: Oklch::TRANSPARENT,
        dashed: false,
    }
}

#[test]
fn a_pulsing_quad_damages_only_its_own_footprint_every_frame() {
    let mut rig = rig();
    rig.scene.insert(pulse());
    rig.scene.insert(quad(300.0, 200.0));
    rig.scene.insert(DisplayItem::PopQuadPulse);
    assert_eq!(settle(&mut rig, 1.0), Plan::Full);
    let plan = settle(&mut rig, 1.0);
    let Plan::Regions(regions) = &plan else {
        panic!("expected regions, got {plan:?}")
    };
    assert!(covers(
        &plan,
        Rect {
            x: 300.0,
            y: 200.0,
            w: 30.0,
            h: 30.0
        }
    ));
    let area: f32 = regions.iter().map(|r| r.w * r.h).sum();
    assert!(area < 40.0 * 40.0, "{area}");
    assert!(regions
        .iter()
        .all(|r| !(r.x < 100.0 && r.right() > 100.0 && r.y < 50.0 && r.bottom() > 50.0)));
}

fn breathing_key(id: NodeId) -> LayerKey {
    let raw = id.raw();
    LayerKey {
        index: raw.index,
        generation: raw.generation,
    }
}

fn plan_lifting(rig: &mut Rig, lifted: &[LayerKey]) -> Plan {
    let last = LastLowering {
        lifted,
        ..LastLowering::SETTLED
    };
    let plan = rig.planner.plan(&rig.scene, &rig.runs, SIZE, 1.0, last);
    rig.planner.commit();
    plan
}

const BREATHING_DOT: Rect = Rect {
    x: 300.0,
    y: 200.0,
    w: 30.0,
    h: 30.0,
};

fn breathing_dot(rig: &mut Rig) -> LayerKey {
    let pulse = rig.scene.insert(pulse());
    rig.scene.insert(quad(BREATHING_DOT.x, BREATHING_DOT.y));
    rig.scene.insert(DisplayItem::PopQuadPulse);
    breathing_key(pulse)
}

#[test]
fn a_pulse_the_compositor_breathes_stops_repainting_once_it_has_moved_there() {
    let mut rig = rig();
    let dot = breathing_dot(&mut rig);
    settle(&mut rig, 1.0);
    let moving = plan_lifting(&mut rig, &[dot]);
    assert!(covers(&moving, BREATHING_DOT), "{moving:?}");
    let steady = plan_lifting(&mut rig, &[dot]);
    assert!(untouched(regions(&steady), 315.0, 215.0), "{steady:?}");
}

#[test]
fn a_pulse_that_leaves_the_compositor_repaints_in_the_frame_that_takes_it_back() {
    let mut rig = rig();
    let dot = breathing_dot(&mut rig);
    settle(&mut rig, 1.0);
    plan_lifting(&mut rig, &[dot]);
    plan_lifting(&mut rig, &[dot]);
    let back = plan_lifting(&mut rig, &[]);
    assert!(covers(&back, BREATHING_DOT), "{back:?}");
}

#[test]
fn a_pulse_under_a_transform_damages_the_transformed_footprint() {
    let mut rig = rig();
    rig.scene
        .insert(DisplayItem::PushTransform(Transform2D::translate(5.0, 7.0)));
    rig.scene.insert(pulse());
    rig.scene.insert(quad(300.0, 200.0));
    rig.scene.insert(DisplayItem::PopQuadPulse);
    rig.scene.insert(DisplayItem::PopTransform);
    settle(&mut rig, 1.0);
    let plan = settle(&mut rig, 1.0);
    assert!(matches!(plan, Plan::Regions(_)), "{plan:?}");
    assert!(covers(
        &plan,
        Rect {
            x: 305.0,
            y: 207.0,
            w: 30.0,
            h: 30.0
        }
    ));
}

#[test]
fn a_pulse_behind_a_blur_repaints_the_whole_blur_zone_and_nothing_far_from_it() {
    let mut rig = rig();
    rig.scene.insert(blur_at(290.0, 190.0));
    rig.scene.insert(pulse());
    rig.scene.insert(quad(300.0, 200.0));
    rig.scene.insert(DisplayItem::PopQuadPulse);
    settle(&mut rig, 1.0);
    let plan = settle(&mut rig, 1.0);
    let zone = Rect {
        x: 290.0 - 2.0,
        y: 190.0 - 2.0,
        w: 50.0 + 4.0,
        h: 50.0 + 4.0,
    };
    assert!(covers(&plan, zone));
    let Plan::Regions(regions) = &plan else {
        panic!("expected regions, got {plan:?}")
    };
    assert!(regions
        .iter()
        .all(|r| !(r.x < 100.0 && r.right() > 100.0 && r.y < 50.0 && r.bottom() > 50.0)));
}

#[test]
fn a_change_over_a_frame_wide_backdrop_blur_repaints_only_its_surroundings() {
    let mut rig = rig();
    rig.scene.insert(DisplayItem::BackdropBlur {
        bounds: Rect {
            x: 0.0,
            y: 0.0,
            w: 400.0,
            h: 300.0,
        },
        radius: 4.0,
    });
    let hovered = rig.scene.insert(block(300.0, 200.0));
    settle(&mut rig, 1.0);
    rig.scene.update(hovered, block(301.0, 200.0));
    let plan = settle(&mut rig, 1.0);
    assert!(untouched(regions(&plan), 100.0, 100.0), "{plan:?}");
}

#[test]
fn a_rounded_glass_that_swallows_most_of_the_frame_repaints_fully() {
    let mut rig = rig();
    rig.scene.insert(DisplayItem::BackdropBlurRounded {
        bounds: Rect {
            x: 0.0,
            y: 0.0,
            w: 400.0,
            h: 280.0,
        },
        radius: 8.0,
        corners: aqua_core::geometry::CornerRadii::uniform(12.0),
    });
    rig.scene.insert(pulse());
    rig.scene.insert(quad(300.0, 200.0));
    rig.scene.insert(DisplayItem::PopQuadPulse);
    settle(&mut rig, 1.0);
    assert_eq!(settle(&mut rig, 1.0), Plan::Full);
}

fn shape_paint(_: Rect, target: Rect, _: &[f32]) -> Vec<DisplayItem> {
    vec![quad(target.x, target.y)]
}

fn breathing_paint(_: Rect, target: Rect, _: &[f32]) -> Vec<DisplayItem> {
    vec![pulse(), quad(target.x, target.y), DisplayItem::PopQuadPulse]
}

const SHAPE_CANVAS: Rect = Rect {
    x: 10.0,
    y: 140.0,
    w: 100.0,
    h: 120.0,
};

const SHAPE_REACH: Rect = Rect {
    x: 10.0,
    y: 190.0,
    w: 100.0,
    h: 45.0,
};

fn shape_with(
    paint: fn(Rect, Rect, &[f32]) -> Vec<DisplayItem>,
    canvas: Rect,
    reach: Rect,
    target: Rect,
) -> DisplayItem {
    shape_carrying(paint, &[], canvas, reach, target)
}

fn shape_carrying(
    paint: fn(Rect, Rect, &[f32]) -> Vec<DisplayItem>,
    parameters: &[f32],
    canvas: Rect,
    reach: Rect,
    target: Rect,
) -> DisplayItem {
    DisplayItem::Shape {
        bounds: canvas,
        damage: reach,
        program: std::sync::Arc::new(aqua_core::shape::ShapeProgram {
            name: "test.morph".into(),
            parameters: std::sync::Arc::from(parameters),
            paint,
        }),
        target,
        transition: aqua_core::shape::ShapeTransition {
            duration: std::time::Duration::from_secs(1),
            easing: [0.0, 0.0, 1.0, 1.0],
            vertical_reveal: false,
        },
    }
}

fn resting_at(x: f32) -> Rect {
    Rect {
        x,
        y: 200.0,
        w: 30.0,
        h: 30.0,
    }
}

fn shape(target: Rect) -> DisplayItem {
    shape_with(shape_paint, SHAPE_CANVAS, SHAPE_REACH, target)
}

fn pulsing_quad(scene: &mut Scene, x: f32, y: f32) {
    scene.insert(pulse());
    scene.insert(quad(x, y));
    scene.insert(DisplayItem::PopQuadPulse);
}

fn shape_rig() -> (Rig, NodeId) {
    let mut rig = rig();
    let shape = rig.scene.insert(shape(resting_at(20.0)));
    pulsing_quad(&mut rig.scene, 300.0, 200.0);
    settle(&mut rig, 1.0);
    (rig, shape)
}

#[test]
fn a_shape_at_rest_stays_out_of_an_unrelated_pulse_repaint() {
    let (mut rig, _) = shape_rig();
    let plan = settle(&mut rig, 1.0);
    assert!(untouched(regions(&plan), 60.0, 210.0), "{plan:?}");
}

#[test]
fn only_the_moving_shape_repaints_and_it_repaints_its_whole_canvas() {
    let (mut rig, moving_id) = shape_rig();
    let other = Rect {
        x: 150.0,
        y: 20.0,
        w: 100.0,
        h: 60.0,
    };
    rig.scene
        .insert(shape_with(shape_paint, other, other, resting_at(160.0)));
    settle(&mut rig, 1.0);
    let moving = [moving_id];
    let last = LastLowering {
        moving_shapes: &moving,
        ..LastLowering::SETTLED
    };
    let plan = rig.planner.plan(&rig.scene, &rig.runs, SIZE, 1.0, last);
    rig.planner.commit();
    assert!(covers(&plan, SHAPE_CANVAS), "{plan:?}");
    assert!(untouched(regions(&plan), 200.0, 50.0), "{plan:?}");
}

fn frosted_paint(_: Rect, target: Rect, _: &[f32]) -> Vec<DisplayItem> {
    vec![DisplayItem::BackdropBlur {
        bounds: target,
        radius: 8.0,
    }]
}

#[test]
fn damage_that_reaches_a_blur_a_shape_paints_widens_to_its_blur_zone() {
    let mut rig = rig();
    let glass = Rect {
        x: 200.0,
        y: 200.0,
        w: 50.0,
        h: 50.0,
    };
    rig.scene
        .insert(shape_with(frosted_paint, SHAPE_CANVAS_FAR, glass, glass));
    settle(&mut rig, 1.0);
    rig.scene.update(rig.blocks[0], block(200.0, 190.0));
    let plan = settle(&mut rig, 1.0);
    assert!(
        covers(
            &plan,
            Rect {
                x: 200.0 - 2.0,
                y: 200.0 - 2.0,
                w: 50.0 + 4.0,
                h: 50.0 + 4.0
            }
        ),
        "{plan:?}"
    );
}

fn frosted_aside_paint(_: Rect, target: Rect, _: &[f32]) -> Vec<DisplayItem> {
    vec![
        DisplayItem::PushTransform(Transform2D::translate(100.0, 0.0)),
        DisplayItem::BackdropBlur {
            bounds: target,
            radius: 8.0,
        },
        DisplayItem::PopTransform,
    ]
}

#[test]
fn a_blur_a_shape_paints_under_its_own_transform_widens_damage_where_it_lands() {
    let mut rig = rig();
    let glass = Rect {
        x: 200.0,
        y: 200.0,
        w: 50.0,
        h: 50.0,
    };
    rig.scene.insert(shape_with(
        frosted_aside_paint,
        SHAPE_CANVAS_FAR,
        glass,
        glass.translate(-100.0, 0.0),
    ));
    settle(&mut rig, 1.0);
    rig.scene.update(rig.blocks[0], block(200.0, 190.0));
    let plan = settle(&mut rig, 1.0);
    assert!(
        covers(
            &plan,
            Rect {
                x: 200.0 - 2.0,
                y: 200.0 - 2.0,
                w: 50.0 + 4.0,
                h: 50.0 + 4.0
            }
        ),
        "{plan:?}"
    );
}

const SHAPE_CANVAS_FAR: Rect = Rect {
    x: 150.0,
    y: 150.0,
    w: 150.0,
    h: 150.0,
};

#[test]
fn a_shape_inside_a_pulse_repaints_everything_it_paints() {
    let mut rig = rig();
    rig.scene.insert(pulse());
    rig.scene.insert(shape(resting_at(20.0)));
    rig.scene.insert(DisplayItem::PopQuadPulse);
    settle(&mut rig, 1.0);
    let plan = settle(&mut rig, 1.0);
    assert!(covers(&plan, SHAPE_CANVAS), "{plan:?}");
}

struct Live {
    scene: Scene,
    fonts: aqua_text::SharedFonts,
    runs: SharedRuns,
    planner: DamagePlanner,
    lowering: aqua::render::lower::Lowering,
    report: aqua::render::lower::LowerReport,
}

impl Live {
    fn new(scene: Scene) -> Self {
        let runs = SharedRuns::new();
        let fonts = aqua_text::SharedFonts::new();
        Live {
            scene,
            lowering: aqua::render::lower::Lowering::new(fonts.clone(), runs.clone()),
            fonts,
            runs,
            planner: DamagePlanner::new(),
            report: aqua::render::lower::LowerReport::default(),
        }
    }

    fn frame(&mut self, seconds: f64) -> (Plan, Vec<aqua_graph::PaintCommand>) {
        let plan = self.planner.plan(
            &self.scene,
            &self.runs,
            SIZE,
            1.0,
            self.report.last_lowering(),
        );
        self.lowering.set_cull(match &plan {
            Plan::Full => None,
            Plan::Regions(regions) => regions.iter().copied().reduce(Rect::union),
        });
        let (commands, _, report) = self.lowering.commands(
            &self.scene,
            SIZE,
            1.0,
            aqua_protocol::Instant::from_secs_f64(seconds),
        );
        self.planner.commit();
        self.report = report;
        (plan, commands)
    }
}

fn quads_at(commands: &[aqua_graph::PaintCommand], x: f32) -> usize {
    commands
        .iter()
        .filter(|command| {
            matches!(command, aqua_graph::PaintCommand::Quad(quad) if (quad.bounds.x - x).abs() < 0.5)
        })
        .count()
}

#[test]
fn a_shape_culled_while_resting_morphs_when_retargeted_and_stops_once_settled() {
    let mut scene = Scene::new();
    let shape_id = scene.insert(shape(resting_at(20.0)));
    pulsing_quad(&mut scene, 300.0, 200.0);
    let mut live = Live::new(scene);
    live.frame(1.0);
    for step in 1..4 {
        let (plan, commands) = live.frame(1.0 + f64::from(step) * 0.1);
        assert!(untouched(regions(&plan), 60.0, 210.0), "{plan:?}");
        assert_eq!(quads_at(&commands, 20.0), 0);
    }
    live.scene.update(shape_id, shape(resting_at(80.0)));
    live.frame(2.0);
    assert!(live.report.shape_animation);
    let (plan, commands) = live.frame(2.5);
    assert!(covers(&plan, SHAPE_REACH), "{plan:?}");
    assert_eq!(quads_at(&commands, 50.0), 1, "{commands:?}");
    let (plan, commands) = live.frame(3.05);
    assert!(covers(&plan, SHAPE_REACH), "{plan:?}");
    assert_eq!(quads_at(&commands, 80.0), 1, "{commands:?}");
    assert!(!live.report.shape_animation);
    let (plan, _) = live.frame(3.1);
    assert!(untouched(regions(&plan), 60.0, 210.0), "{plan:?}");
}

#[test]
fn a_shape_that_paints_its_own_pulse_keeps_repainting_what_it_paints() {
    let mut scene = Scene::new();
    scene.insert(shape_with(
        breathing_paint,
        SHAPE_CANVAS,
        SHAPE_REACH,
        resting_at(20.0),
    ));
    pulsing_quad(&mut scene, 300.0, 200.0);
    let mut live = Live::new(scene);
    live.frame(1.0);
    live.frame(1.1);
    for step in 2..5 {
        let (plan, commands) = live.frame(1.0 + f64::from(step) * 0.1);
        assert!(covers(&plan, SHAPE_CANVAS), "{plan:?}");
        assert_eq!(quads_at(&commands, 20.0), 1, "{commands:?}");
    }
}

#[test]
fn a_pulsing_shape_that_morphs_still_counts_as_a_morph() {
    let mut scene = Scene::new();
    let id = scene.insert(shape_with(
        breathing_paint,
        SHAPE_CANVAS,
        SHAPE_REACH,
        resting_at(20.0),
    ));
    let mut live = Live::new(scene);
    live.frame(1.0);
    live.scene.update(
        id,
        shape_with(breathing_paint, SHAPE_CANVAS, SHAPE_REACH, resting_at(80.0)),
    );
    live.frame(2.0);
    assert!(live.report.shape_animation);
    let (plan, commands) = live.frame(2.5);
    assert!(covers(&plan, SHAPE_CANVAS), "{plan:?}");
    assert_eq!(quads_at(&commands, 50.0), 1, "{commands:?}");
}

#[test]
fn a_shimmer_repaints_a_shape_that_paints_text_and_leaves_one_that_paints_none() {
    let mut rig = rig();
    let (run, _) = laid_run(&rig.runs, "Worked", 1.0);
    let quads_only = Rect {
        x: 150.0,
        y: 20.0,
        w: 100.0,
        h: 60.0,
    };
    rig.scene.insert(shimmer_over(SHAPE_CANVAS));
    rig.scene.insert(shape_carrying(
        labelled_paint,
        &[run.id as f32],
        SHAPE_CANVAS,
        SHAPE_REACH,
        resting_at(20.0),
    ));
    rig.scene.insert(shape_with(
        shape_paint,
        quads_only,
        quads_only,
        resting_at(160.0),
    ));
    rig.scene.insert(DisplayItem::PopHslTextColorMap);
    pulsing_quad(&mut rig.scene, 300.0, 200.0);
    settle(&mut rig, 1.0);
    let plan = settle(&mut rig, 1.0);
    assert!(covers(&plan, SHAPE_CANVAS), "{plan:?}");
    assert!(untouched(regions(&plan), 200.0, 50.0), "{plan:?}");
}

fn turned(radians: f32, tx: f32, ty: f32) -> Transform2D {
    let (sin, cos) = radians.sin_cos();
    Transform2D {
        a: cos,
        b: sin,
        c: -sin,
        d: cos,
        tx,
        ty,
    }
}

fn counter_turned_frost_paint(_: Rect, target: Rect, _: &[f32]) -> Vec<DisplayItem> {
    vec![
        DisplayItem::PushTransform(turned(std::f32::consts::FRAC_PI_4, 0.0, 0.0)),
        DisplayItem::BackdropBlur {
            bounds: target,
            radius: 2.0,
        },
        DisplayItem::PopTransform,
    ]
}

#[test]
fn a_blur_a_turned_shape_paints_counts_as_wide_as_lowering_boxes_it() {
    let mut rig = rig();
    let canvas = Rect {
        x: -150.0,
        y: -150.0,
        w: 300.0,
        h: 300.0,
    };
    let glass = Rect {
        x: -100.0,
        y: -10.0,
        w: 200.0,
        h: 20.0,
    };
    rig.scene.insert(DisplayItem::PushTransform(turned(
        -std::f32::consts::FRAC_PI_4,
        200.0,
        150.0,
    )));
    rig.scene
        .insert(shape_with(counter_turned_frost_paint, canvas, glass, glass));
    rig.scene.insert(DisplayItem::PopTransform);
    settle(&mut rig, 1.0);
    rig.scene.update(rig.blocks[2], block(120.0, 45.0));
    let plan = settle(&mut rig, 1.0);
    assert!(
        covers(
            &plan,
            Rect {
                x: 150.0,
                y: 240.0,
                w: 20.0,
                h: 20.0
            }
        ),
        "{plan:?}"
    );
}

#[test]
fn a_repaint_anywhere_on_a_shapes_canvas_redraws_the_shape() {
    let mut scene = Scene::new();
    scene.insert(shape(Rect {
        x: 20.0,
        y: 150.0,
        w: 30.0,
        h: 30.0,
    }));
    let mut live = Live::new(scene);
    live.frame(1.0);
    live.lowering.set_cull(Some(Rect {
        x: 15.0,
        y: 145.0,
        w: 40.0,
        h: 30.0,
    }));
    let (commands, _, _) = live.lowering.commands(
        &live.scene,
        SIZE,
        1.0,
        aqua_protocol::Instant::from_secs_f64(1.1),
    );
    assert_eq!(quads_at(&commands, 20.0), 1, "{commands:?}");
}

#[test]
fn shapes_clipped_out_of_view_give_up_their_motion_slots() {
    let mut scene = Scene::new();
    let open = Rect {
        x: 0.0,
        y: 0.0,
        w: 400.0,
        h: 300.0,
    };
    let clip = scene.insert(DisplayItem::PushClip {
        bounds: open,
        radius: 0.0,
    });
    for index in 0..64 {
        let x = (index % 16) as f32 * 20.0;
        let y = (index / 16) as f32 * 20.0;
        let cell = Rect {
            x,
            y,
            w: 20.0,
            h: 20.0,
        };
        scene.insert(shape_with(shape_paint, cell, cell, cell));
    }
    scene.insert(DisplayItem::PopClip);
    let visible = scene.insert(shape(resting_at(20.0)));
    let mut live = Live::new(scene);
    live.frame(1.0);
    live.scene.update(
        clip,
        DisplayItem::PushClip {
            bounds: Rect {
                x: 390.0,
                y: 290.0,
                w: 1.0,
                h: 1.0,
            },
            radius: 0.0,
        },
    );
    live.frame(1.1);
    live.planner.invalidate();
    live.frame(1.2);
    live.scene.update(visible, shape(resting_at(80.0)));
    live.frame(2.0);
    let (_, commands) = live.frame(2.5);
    assert_eq!(quads_at(&commands, 50.0), 1, "{commands:?}");
}

fn worked_layout() -> aqua_text::TextLayout {
    let mut layout = aqua_text::TextLayout::new();
    layout.set_text(
        "Worked",
        &aqua_text::TextStyle {
            size_px: 16.0,
            line_height_px: 24.0,
            ..aqua_text::TextStyle::default()
        },
    );
    layout
}

fn labelled_paint(_: Rect, target: Rect, parameters: &[f32]) -> Vec<DisplayItem> {
    vec![DisplayItem::Text {
        gradient: None,
        at: [target.x, target.y],
        run: aqua_core::scene::TextRun {
            id: parameters[0] as u64,
            revision: 1,
        },
        color: Oklch::from_hex("#ffffff").unwrap(),
        opacity: 1.0,
    }]
}

#[test]
fn a_shape_whose_text_was_still_laying_out_repaints_once_the_text_is_ready() {
    let mut scene = Scene::new();
    pulsing_quad(&mut scene, 300.0, 200.0);
    let mut live = Live::new(scene);
    let (run, _) = live.runs.lock().insert(worked_layout());
    live.scene.insert(shape_carrying(
        labelled_paint,
        &[run.0 as f32],
        SHAPE_CANVAS,
        SHAPE_REACH,
        resting_at(20.0),
    ));
    live.frame(1.0);
    assert!(!live.report.last_lowering().settled);
    let mut ready = worked_layout();
    ready.layout(&mut live.fonts.lock());
    live.runs.lock().update(run, ready);
    let (plan, _) = live.frame(1.1);
    assert!(covers(&plan, SHAPE_CANVAS), "{plan:?}");
    assert!(live.report.last_lowering().settled);
    let (plan, _) = live.frame(1.2);
    assert!(untouched(regions(&plan), 60.0, 210.0), "{plan:?}");
}

#[test]
fn a_shimmer_in_a_scrolled_view_repaints_only_the_text_it_sweeps() {
    let mut rig = rig();
    let (run, width) = laid_run(&rig.runs, "Thinking", 1.0);
    rig.scene
        .insert(DisplayItem::PushTransform(Transform2D::translate(
            0.0, -500.0,
        )));
    rig.scene.insert(shimmer_over(Rect {
        x: 10.0,
        y: 520.0,
        w: 80.0,
        h: 24.0,
    }));
    rig.scene
        .insert(DisplayItem::PushTransform(Transform2D::translate(
            0.0, 500.0,
        )));
    rig.scene.insert(text_at(&run, 10.0, 20.0));
    rig.scene.insert(DisplayItem::PopTransform);
    rig.scene.insert(DisplayItem::PopHslTextColorMap);
    rig.scene.insert(DisplayItem::PopTransform);
    settle(&mut rig, 1.0);
    let plan = settle(&mut rig, 1.0);
    assert!(covers(
        &plan,
        Rect {
            x: 10.0,
            y: 20.0,
            w: width,
            h: 16.0
        }
    ));
    assert!(untouched(regions(&plan), 50.0, 150.0), "{plan:?}");
}

#[test]
fn a_shimmer_over_a_wide_row_repaints_only_the_text_it_sweeps() {
    let mut rig = rig();
    let (run, width) = laid_run(&rig.runs, "Thinking", 1.0);
    rig.scene.insert(shimmer_over(Rect {
        x: 10.0,
        y: 20.0,
        w: 600.0,
        h: 24.0,
    }));
    rig.scene.insert(text_at(&run, 10.0, 20.0));
    rig.scene.insert(DisplayItem::PopHslTextColorMap);
    settle(&mut rig, 1.0);
    let plan = settle(&mut rig, 1.0);
    assert!(covers(
        &plan,
        Rect {
            x: 10.0,
            y: 20.0,
            w: width,
            h: 16.0
        }
    ));
    assert!(
        untouched(regions(&plan), 10.0 + width + 60.0, 30.0),
        "{plan:?}"
    );
}

#[test]
fn shapes_moved_off_the_surface_give_up_their_motion_slots() {
    let mut scene = Scene::new();
    let shift = scene.insert(DisplayItem::PushTransform(Transform2D::IDENTITY));
    for index in 0..64 {
        let x = (index % 16) as f32 * 20.0;
        let y = (index / 16) as f32 * 20.0;
        let cell = Rect {
            x,
            y,
            w: 20.0,
            h: 20.0,
        };
        scene.insert(shape_with(shape_paint, cell, cell, cell));
    }
    scene.insert(DisplayItem::PopTransform);
    let visible = scene.insert(shape(resting_at(20.0)));
    let mut live = Live::new(scene);
    live.frame(1.0);
    live.scene.update(
        shift,
        DisplayItem::PushTransform(Transform2D::translate(5000.0, 0.0)),
    );
    live.frame(1.1);
    live.planner.invalidate();
    live.frame(1.2);
    live.scene.update(visible, shape(resting_at(80.0)));
    live.frame(2.0);
    let (_, commands) = live.frame(2.5);
    assert_eq!(quads_at(&commands, 50.0), 1, "{commands:?}");
}

mod differential {
    use aqua::render::damage::{DamagePlanner, LastLowering, Plan};
    use aqua_core::geometry::Transform2D;
    use aqua_core::{DisplayItem, NodeId, Oklch, Rect, Size};
    use aqua_gpu_ref::RefBackend;
    use aqua_graph::{plan_paint, plan_repaint_parts, Extent, PlanLimits, Repaint};
    use aqua_protocol::{FrameInputs, GpuBackend, GpuReadback, PresentHint, SurfaceTarget};
    use aqua_scene::Scene;
    use aqua_text::SharedRuns;
    use aqua_transport::{GeometryLowering, LowerContext, Lowering};

    const WIDTH: u32 = 160;
    const HEIGHT: u32 = 120;

    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self, bound: u32) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) % u64::from(bound)) as u32
        }
    }

    fn item(rng: &mut Lcg) -> DisplayItem {
        let colors = ["#cc3344", "#33aa55", "#3355cc", "#ddcc22", "#aa22cc"];
        let shadow = match rng.next(3) {
            0 => Some((
                2.0,
                3.0,
                4.0,
                Oklch::from_hex("#000000").unwrap().with_alpha(0.5),
            )),
            _ => None,
        };
        DisplayItem::Rect {
            bounds: Rect {
                x: rng.next(120) as f32,
                y: rng.next(90) as f32,
                w: 8.0 + rng.next(28) as f32,
                h: 8.0 + rng.next(28) as f32,
            },
            radius: rng.next(6) as f32,
            fill: Oklch::from_hex(colors[rng.next(5) as usize]).unwrap(),
            border_width: 0.0,
            border_color: Oklch::TRANSPARENT,
            shadow,
        }
    }

    fn render(backend: &mut RefBackend, scene: &Scene, scale: f32) -> Vec<u8> {
        let size = Size {
            w: WIDTH as f32 / scale,
            h: HEIGHT as f32 / scale,
        };
        let lowered = GeometryLowering.lower(
            scene,
            &LowerContext {
                size,
                scale,
                now: aqua_protocol::Instant::ZERO,
            },
        );
        let extent = Extent {
            width: WIDTH,
            height: HEIGHT,
        };
        let plan = plan_paint(
            extent,
            Oklch::from_hex("#101418").unwrap(),
            &lowered.commands,
        )
        .unwrap();
        let surface = backend
            .create_surface(SurfaceTarget::Offscreen(extent))
            .unwrap();
        backend.execute(&plan, &FrameInputs::new(surface)).unwrap();
        backend.present(surface, PresentHint::Vsync).unwrap();
        backend.read_surface(surface).unwrap().rgba8
    }

    fn splice(base: &mut [u8], fresh: &[u8], regions: &[Rect]) {
        for region in regions {
            let x0 = region.x.max(0.0) as usize;
            let y0 = region.y.max(0.0) as usize;
            let x1 = (region.right().ceil() as usize).min(WIDTH as usize);
            let y1 = (region.bottom().ceil() as usize).min(HEIGHT as usize);
            for y in y0..y1 {
                let from = (y * WIDTH as usize + x0) * 4;
                let to = (y * WIDTH as usize + x1) * 4;
                base[from..to].copy_from_slice(&fresh[from..to]);
            }
        }
    }

    fn run(scale: f32, seed: u64) {
        run_with(scale, seed, false);
    }

    fn run_with(scale: f32, seed: u64, blurred: bool) {
        let mut rng = Lcg(seed);
        let mut scene = Scene::new();
        let mut nodes: Vec<NodeId> = (0..10).map(|_| scene.insert(item(&mut rng))).collect();
        if blurred {
            scene.insert(DisplayItem::BackdropBlur {
                bounds: Rect {
                    x: 50.0,
                    y: 30.0,
                    w: 50.0,
                    h: 40.0,
                },
                radius: 3.0,
            });
        }
        let push = scene.insert(DisplayItem::PushTransform(Transform2D::translate(0.0, 0.0)));
        let grouped: Vec<NodeId> = (0..3).map(|_| scene.insert(item(&mut rng))).collect();
        scene.insert(DisplayItem::PopTransform);
        let runs = SharedRuns::new();
        let mut planner = DamagePlanner::new();
        let size = Size {
            w: WIDTH as f32 / scale,
            h: HEIGHT as f32 / scale,
        };
        let mut backend = RefBackend::new();
        let mut shown = render(&mut backend, &scene, scale);
        planner.plan(&scene, &runs, size, scale, LastLowering::SETTLED);
        planner.commit();
        let mut partial = 0;
        for step in 0..30 {
            match rng.next(5) {
                0 => {
                    let at = rng.next(nodes.len() as u32) as usize;
                    scene.update(nodes[at], item(&mut rng));
                }
                1 => {
                    let at = rng.next(nodes.len() as u32) as usize;
                    scene.remove(nodes.remove(at));
                    nodes.push(scene.insert(item(&mut rng)));
                }
                2 => {
                    scene.update(
                        push,
                        DisplayItem::PushTransform(Transform2D::translate(
                            rng.next(40) as f32,
                            rng.next(30) as f32,
                        )),
                    );
                }
                3 => {
                    let at = rng.next(grouped.len() as u32) as usize;
                    scene.update(grouped[at], item(&mut rng));
                }
                _ => {
                    nodes.push(scene.insert(item(&mut rng)));
                }
            }
            let plan = planner.plan(&scene, &runs, size, scale, LastLowering::SETTLED);
            planner.commit();
            let fresh = render(&mut backend, &scene, scale);
            match &plan {
                Plan::Full => shown = fresh,
                Plan::Regions(regions) => {
                    partial += 1;
                    splice(&mut shown, &fresh, regions);
                    assert_eq!(
                        shown, fresh,
                        "seed {seed} scale {scale} step {step}: damage {regions:?} missed a change"
                    );
                }
            }
        }
        assert!(partial > 10, "seed {seed}: only {partial} partial frames");
    }

    #[test]
    fn partial_regions_reproduce_the_full_render() {
        (1..=6).for_each(|seed| run(1.0, seed));
    }

    #[test]
    fn partial_regions_reproduce_the_full_render_around_a_backdrop_blur() {
        [21, 22, 23, 25, 26, 27]
            .into_iter()
            .for_each(|seed| run_with(1.0, seed, true));
    }

    const WORST_ROUNDING: u8 = 2;

    fn draw(
        backend: &mut RefBackend,
        scene: &Scene,
        size: Size,
        scale: f32,
        repaint: Option<Repaint>,
    ) -> Vec<u8> {
        let mut commands = GeometryLowering
            .lower(
                scene,
                &LowerContext {
                    size,
                    scale,
                    now: aqua_protocol::Instant::ZERO,
                },
            )
            .commands;
        if let Some(repaint) = repaint {
            aqua::render::cull::cull(&mut commands, &[repaint.drawn]);
        }
        let extent = Extent {
            width: WIDTH,
            height: HEIGHT,
        };
        let clear = Oklch::from_hex("#101418").unwrap();
        let plan = plan_repaint_parts(
            extent,
            clear,
            &commands,
            repaint.as_slice(),
            PlanLimits::default(),
        )
        .unwrap();
        let surface = backend
            .create_surface(SurfaceTarget::Offscreen(extent))
            .unwrap();
        backend.execute(&plan, &FrameInputs::new(surface)).unwrap();
        backend.present(surface, PresentHint::Vsync).unwrap();
        backend.read_surface(surface).unwrap().rgba8
    }

    fn frost(x: f32, y: f32, w: f32, h: f32, radius: f32) -> DisplayItem {
        DisplayItem::BackdropBlur {
            bounds: Rect { x, y, w, h },
            radius,
        }
    }

    fn redraw_parts_of(frosts: &[DisplayItem], scale: f32, seed: u64) {
        let mut rng = Lcg(seed);
        let mut scene = Scene::new();
        let mut nodes: Vec<NodeId> = Vec::new();
        for frost in frosts {
            nodes.extend((0..6).map(|_| scene.insert(item(&mut rng))));
            scene.insert(frost.clone());
        }
        nodes.extend((0..6).map(|_| scene.insert(item(&mut rng))));
        let runs = SharedRuns::new();
        let mut planner = DamagePlanner::new();
        let size = Size {
            w: WIDTH as f32 / scale,
            h: HEIGHT as f32 / scale,
        };
        let mut backend = RefBackend::new();
        let mut shown = draw(&mut backend, &scene, size, scale, None);
        planner.plan(&scene, &runs, size, scale, LastLowering::SETTLED);
        planner.commit();
        let mut layered = 0;
        for step in 0..30 {
            let at = rng.next(nodes.len() as u32) as usize;
            scene.update(nodes[at], item(&mut rng));
            let plan = planner.plan(&scene, &runs, size, scale, LastLowering::SETTLED);
            planner.commit();
            let fresh = draw(&mut backend, &scene, size, scale, None);
            let Plan::Regions(regions) = plan else {
                shown = fresh;
                continue;
            };
            let bound = regions.into_iter().reduce(Rect::union).unwrap();
            let repaint = planner.repaint(planner.repaint_bounds(bound));
            layered += usize::from(repaint.drawn != repaint.shown);
            let part = draw(&mut backend, &scene, size, scale, Some(repaint));
            splice(&mut shown, &part, &[repaint.shown]);
            let worst = shown
                .iter()
                .zip(&fresh)
                .map(|(partial, full)| partial.abs_diff(*full))
                .max()
                .unwrap();
            assert!(
                worst <= WORST_ROUNDING,
                "seed {seed} scale {scale} step {step}: {repaint:?} is off by {worst}"
            );
        }
        assert!(layered > 10, "seed {seed}: only {layered} layered frames");
    }

    #[test]
    fn redrawing_part_of_a_frame_wide_backdrop_blur_matches_the_full_render() {
        let whole = frost(0.0, 0.0, 160.0, 120.0, 3.0);
        [31, 32]
            .into_iter()
            .for_each(|seed| redraw_parts_of(std::slice::from_ref(&whole), 1.0, seed));
    }

    #[test]
    fn redrawing_part_of_stacked_backdrop_blurs_matches_the_full_render() {
        let stacked = [
            frost(0.0, 0.0, 120.0, 12.0, 2.0),
            frost(0.0, 12.0, 160.0, 108.0, 2.0),
            frost(30.0, 20.0, 100.0, 80.0, 3.0),
        ];
        [41, 42]
            .into_iter()
            .for_each(|seed| redraw_parts_of(&stacked, 1.0, seed));
    }

    #[test]
    fn redrawing_part_of_blurs_inside_rounded_clips_matches_the_full_render() {
        let clipped = [
            DisplayItem::PushRoundedClip {
                bounds: Rect {
                    x: 10.0,
                    y: 8.0,
                    w: 140.0,
                    h: 104.0,
                },
                corners: aqua_core::geometry::CornerRadii::uniform(14.0),
            },
            frost(20.0, 16.0, 120.0, 88.0, 2.0),
            DisplayItem::BackdropBlurRounded {
                bounds: Rect {
                    x: 40.0,
                    y: 30.0,
                    w: 70.0,
                    h: 50.0,
                },
                radius: 2.0,
                corners: aqua_core::geometry::CornerRadii::uniform(8.0),
            },
            DisplayItem::PopClip,
        ];
        [61, 62]
            .into_iter()
            .for_each(|seed| redraw_parts_of(&clipped, 1.0, seed));
    }

    #[test]
    fn redrawing_part_of_a_backdrop_blur_matches_the_full_render_at_fractional_scale() {
        let whole = frost(0.0, 0.0, 128.0, 96.0, 2.0);
        [51, 52]
            .into_iter()
            .for_each(|seed| redraw_parts_of(std::slice::from_ref(&whole), 1.25, seed));
    }

    #[test]
    fn partial_regions_reproduce_the_full_render_at_fractional_scale() {
        (11..=14).for_each(|seed| run(1.25, seed));
    }
}

#[test]
fn an_animated_quad_keeps_damaging_across_unchanged_frames() {
    let mut scene = Scene::new();
    scene.insert(DisplayItem::PushQuadPulse(aqua_core::scene::QuadPulse {
        start_ms: 0,
        period_ms: 1000,
        min_opacity: 0.4,
    }));
    scene.insert(DisplayItem::Quad {
        bounds: Rect {
            x: 100.0,
            y: 100.0,
            w: 20.0,
            h: 20.0,
        },
        corners: aqua_core::geometry::CornerRadii::uniform(0.0),
        fill: Oklch::from_hex("#336699").unwrap(),
        border_widths: aqua_core::geometry::Insets::uniform(0.0),
        border_color: Oklch::TRANSPARENT,
        dashed: false,
    });
    scene.insert(DisplayItem::PopQuadPulse);
    let far = scene.insert(block(300.0, 200.0));
    let runs = SharedRuns::new();
    let mut planner = DamagePlanner::new();
    let animated = Rect {
        x: 100.0,
        y: 100.0,
        w: 20.0,
        h: 20.0,
    };
    assert_eq!(
        planner.plan(&scene, &runs, SIZE, 1.0, LastLowering::SETTLED),
        Plan::Full
    );
    planner.commit();
    let first = planner.plan(&scene, &runs, SIZE, 1.0, LastLowering::SETTLED);
    planner.commit();
    let second = planner.plan(&scene, &runs, SIZE, 1.0, LastLowering::SETTLED);
    planner.commit();
    assert!(covers(&first, animated));
    assert_eq!(first, second);
    scene.update(far, block(310.0, 200.0));
    let moved = planner.plan(&scene, &runs, SIZE, 1.0, LastLowering::SETTLED);
    assert!(covers(&moved, animated));
    assert!(covers(
        &moved,
        Rect {
            x: 310.0,
            y: 200.0,
            w: 20.0,
            h: 20.0
        }
    ));
    planner.commit();
    planner.invalidate();
    assert_eq!(
        planner.plan(&scene, &runs, SIZE, 1.0, LastLowering::SETTLED),
        Plan::Full
    );
}

#[test]
fn restyling_a_text_scope_damages_what_it_wraps_and_not_the_whole_frame() {
    let tint = |lightness: f32| {
        DisplayItem::PushHslTextColor(aqua_core::Hsla {
            h: 0.55,
            s: 0.5,
            l: lightness,
            a: 1.0,
        })
    };
    let mut scene = Scene::new();
    let push = scene.insert(tint(0.4));
    scene.insert(block(20.0, 20.0));
    scene.insert(DisplayItem::PopHslTextColor);
    scene.insert(block(300.0, 220.0));
    let runs = SharedRuns::new();
    let mut planner = DamagePlanner::new();
    planner.plan(&scene, &runs, SIZE, 1.0, LastLowering::SETTLED);
    planner.commit();
    scene.update(push, tint(0.8));
    let plan = planner.plan(&scene, &runs, SIZE, 1.0, LastLowering::SETTLED);
    planner.commit();
    assert!(matches!(plan, Plan::Regions(_)), "{plan:?}");
    assert!(covers(
        &plan,
        Rect {
            x: 20.0,
            y: 20.0,
            w: 20.0,
            h: 20.0
        }
    ));
    let Plan::Regions(regions) = &plan else {
        unreachable!()
    };
    assert!(regions.iter().all(|r| r.right() < 200.0));
    scene.insert(tint(0.2));
    scene.insert(block(60.0, 120.0));
    scene.insert(DisplayItem::PopHslTextColor);
    let grown = planner.plan(&scene, &runs, SIZE, 1.0, LastLowering::SETTLED);
    assert!(matches!(grown, Plan::Regions(_)), "{grown:?}");
}

fn laid_run(runs: &SharedRuns, text: &str, scale: f32) -> (aqua_core::scene::TextRun, f32) {
    let fonts = aqua_text::SharedFonts::new();
    let mut layout = aqua_text::TextLayout::new();
    layout.set_text(
        text,
        &aqua_text::TextStyle {
            size_px: 16.0,
            line_height_px: 24.0,
            ..aqua_text::TextStyle::default()
        },
    );
    layout.set_scale(scale);
    layout.layout(&mut fonts.lock());
    let width = layout.laid_out().map(|laid| laid.size.0 / scale).unwrap();
    let (id, revision) = runs.lock().insert(layout);
    (aqua_core::scene::TextRun { id: id.0, revision }, width)
}

fn text_at(run: &aqua_core::scene::TextRun, x: f32, y: f32) -> DisplayItem {
    DisplayItem::Text {
        gradient: None,
        at: [x, y],
        run: run.clone(),
        color: Oklch::from_hex("#ffffff").unwrap(),
        opacity: 1.0,
    }
}

fn shimmer_over(bounds: Rect) -> DisplayItem {
    DisplayItem::PushHslTextShimmer(aqua_core::scene::HslTextShimmer {
        map: aqua_core::scene::HslTextColorMap {
            bounds,
            phase: 0.0,
            spread: 30.0,
            target: aqua_core::HslTextColor {
                hue_degrees: 0.0,
                saturation: 0.0,
                lightness: 1.0,
                alpha: 1.0,
            },
        },
        key: 9,
        duration: std::time::Duration::from_secs(1),
        delay: std::time::Duration::from_secs(2),
    })
}

fn untouched(regions: &[Rect], x: f32, y: f32) -> bool {
    regions
        .iter()
        .all(|r| !(r.x < x && r.right() > x && r.y < y && r.bottom() > y))
}

fn regions(plan: &Plan) -> &[Rect] {
    match plan {
        Plan::Regions(regions) => regions,
        Plan::Full => panic!("expected regions, got a full plan"),
    }
}

#[test]
fn moving_one_copy_of_a_text_run_damages_only_that_copy() {
    let mut rig = rig();
    let (run, _) = laid_run(&rig.runs, "Worked", 1.0);
    rig.scene.insert(text_at(&run, 10.0, 100.0));
    let moving = rig.scene.insert(text_at(&run, 300.0, 260.0));
    settle(&mut rig, 1.0);
    rig.scene.update(moving, text_at(&run, 300.0, 250.0));
    let plan = settle(&mut rig, 1.0);
    assert!(covers(
        &plan,
        Rect {
            x: 300.0,
            y: 250.0,
            w: 20.0,
            h: 20.0
        }
    ));
    assert!(untouched(regions(&plan), 20.0, 110.0), "{plan:?}");
    assert!(untouched(regions(&plan), 180.0, 180.0), "{plan:?}");
}

#[test]
fn a_shimmering_label_repaints_only_its_own_text_when_its_run_is_shown_elsewhere() {
    let mut rig = rig();
    let (run, width) = laid_run(&rig.runs, "Thinking", 1.0);
    rig.scene.insert(text_at(&run, 10.0, 100.0));
    rig.scene.insert(shimmer_over(Rect {
        x: 300.0,
        y: 260.0,
        w: 80.0,
        h: 24.0,
    }));
    rig.scene.insert(text_at(&run, 300.0, 260.0));
    rig.scene.insert(DisplayItem::PopHslTextColorMap);
    settle(&mut rig, 1.0);
    let plan = settle(&mut rig, 1.0);
    assert!(covers(
        &plan,
        Rect {
            x: 300.0,
            y: 260.0,
            w: width,
            h: 16.0
        }
    ));
    assert!(untouched(regions(&plan), 20.0, 110.0), "{plan:?}");
    assert!(untouched(regions(&plan), 180.0, 180.0), "{plan:?}");
}

#[test]
fn text_laid_out_at_a_higher_scale_damages_its_logical_footprint() {
    let mut rig = rig();
    let (run, width) = laid_run(&rig.runs, "Worked", 2.0);
    let moving = rig.scene.insert(text_at(&run, 10.0, 200.0));
    settle(&mut rig, 1.0);
    rig.scene.update(moving, text_at(&run, 10.0, 230.0));
    let plan = settle(&mut rig, 1.0);
    assert!(covers(
        &plan,
        Rect {
            x: 10.0,
            y: 230.0,
            w: width,
            h: 20.0
        }
    ));
    assert!(
        untouched(regions(&plan), 10.0 + width + 30.0, 240.0),
        "{plan:?}"
    );
}

fn spinning_square(rig: &mut Rig) -> LayerKey {
    let spin = rig
        .scene
        .insert(DisplayItem::PushSpin(aqua_core::scene::Spin {
            center: BREATHING_DOT.center(),
            period_ms: 1000,
        }));
    rig.scene.insert(quad(BREATHING_DOT.x, BREATHING_DOT.y));
    rig.scene.insert(DisplayItem::PopSpin);
    breathing_key(spin)
}

fn swept_square() -> Rect {
    let reach = BREATHING_DOT.w * std::f32::consts::FRAC_1_SQRT_2;
    let center = BREATHING_DOT.center();
    Rect {
        x: center.x - reach,
        y: center.y - reach,
        w: reach * 2.0,
        h: reach * 2.0,
    }
}

#[test]
fn a_spinner_turning_in_the_frame_repaints_every_angle_its_corners_reach() {
    let mut rig = rig();
    spinning_square(&mut rig);
    settle(&mut rig, 1.0);
    let plan = settle(&mut rig, 1.0);
    assert!(covers(&plan, swept_square()), "{plan:?}");
}

#[test]
fn a_spinner_the_compositor_turns_stops_repainting_once_it_has_moved_there() {
    let mut rig = rig();
    let spinner = spinning_square(&mut rig);
    settle(&mut rig, 1.0);
    let moving = plan_lifting(&mut rig, &[spinner]);
    assert!(covers(&moving, swept_square()), "{moving:?}");
    let steady = plan_lifting(&mut rig, &[spinner]);
    assert!(untouched(regions(&steady), 315.0, 215.0), "{steady:?}");
}

#[test]
fn opening_and_closing_a_popup_repaints_the_entire_shadow_quad() {
    let mut rig = rig();
    let scale = 1.25;
    settle(&mut rig, scale);
    let bounds = Rect::from_edges(100.0, 80.0, 220.0, 150.0);
    let popup = rig.scene.insert(DisplayItem::Shadow {
        bounds,
        corners: aqua_core::geometry::CornerRadii::uniform(10.0),
        layer: aqua_core::scene::ShadowLayer {
            dx: 0.0,
            dy: 14.0,
            blur: 32.0,
            spread: -6.0,
            inset: false,
            color: Oklch::BLACK,
        },
    });
    let mut lowering =
        aqua::render::lower::Lowering::new(aqua_text::SharedFonts::new(), rig.runs.clone());
    let frame = lowering
        .lower(&rig.scene, SIZE, scale, aqua_graph::PlanLimits::default())
        .unwrap();
    let quad = frame
        .plan
        .passes
        .iter()
        .find_map(|pass| match &pass.kind {
            aqua_graph::PassKind::Shadows { instances } => instances.first(),
            _ => None,
        })
        .expect("the popup casts a shadow");
    assert!(covers(&settle(&mut rig, scale), quad.covered()));
    rig.scene.remove(popup);
    assert!(covers(&settle(&mut rig, scale), quad.covered()));
}

#[test]
fn single_node_sibling_edit_does_not_rerun_unchanged_shape_paint_programs() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    static UNCHANGED_PAINTS: AtomicUsize = AtomicUsize::new(0);
    static EDITED_PAINTS: AtomicUsize = AtomicUsize::new(0);

    fn paint_unchanged(bounds: Rect, _target: Rect, _params: &[f32]) -> Vec<DisplayItem> {
        UNCHANGED_PAINTS.fetch_add(1, Ordering::Relaxed);
        vec![DisplayItem::Rect {
            bounds,
            radius: 0.0,
            fill: Oklch::WHITE,
            border_width: 0.0,
            border_color: Oklch::TRANSPARENT,
            shadow: None,
        }]
    }

    fn paint_edited(bounds: Rect, _target: Rect, _params: &[f32]) -> Vec<DisplayItem> {
        EDITED_PAINTS.fetch_add(1, Ordering::Relaxed);
        vec![DisplayItem::Rect {
            bounds,
            radius: 0.0,
            fill: Oklch::WHITE,
            border_width: 0.0,
            border_color: Oklch::TRANSPARENT,
            shadow: None,
        }]
    }

    let make_shape = |x: f32, y: f32, paint: fn(Rect, Rect, &[f32]) -> Vec<DisplayItem>| {
        let bounds = Rect {
            x,
            y,
            w: 30.0,
            h: 20.0,
        };
        DisplayItem::Shape {
            bounds,
            damage: bounds,
            program: Arc::new(aqua_core::shape::ShapeProgram {
                name: "regression.shape".into(),
                parameters: Arc::from([]),
                paint,
            }),
            target: bounds,
            transition: aqua_core::shape::ShapeTransition {
                duration: std::time::Duration::from_millis(200),
                easing: [0.0, 0.0, 1.0, 1.0],
                vertical_reveal: false,
            },
        }
    };

    let mut scene = Scene::new();
    let runs = SharedRuns::new();
    let mut planner = DamagePlanner::new();
    let sibling = scene.insert(block(10.0, 10.0));
    for i in 0..8 {
        scene.insert(make_shape(50.0 + i as f32 * 35.0, 40.0, paint_unchanged));
    }
    let edited_shape = scene.insert(make_shape(20.0, 120.0, paint_edited));

    // Initial frame runs all shape programs once.
    planner.plan(&scene, &runs, SIZE, 1.0, LastLowering::SETTLED);
    planner.commit();

    // Editing a sibling rect must invoke ZERO unchanged or edited shape paint programs.
    let before_unchanged = UNCHANGED_PAINTS.load(Ordering::Relaxed);
    let before_edited = EDITED_PAINTS.load(Ordering::Relaxed);
    scene.update(sibling, block(15.0, 10.0));
    let plan = planner.plan(&scene, &runs, SIZE, 1.0, LastLowering::SETTLED);
    planner.commit();
    assert!(matches!(plan, Plan::Regions(_)), "{plan:?}");
    assert_eq!(
        UNCHANGED_PAINTS.load(Ordering::Relaxed) - before_unchanged,
        0,
        "unchanged shape paint programs must not run on sibling edit"
    );
    assert_eq!(
        EDITED_PAINTS.load(Ordering::Relaxed) - before_edited,
        0,
        "unrelated shape paint program must not run on sibling edit"
    );

    // Editing one shape must run ONLY that shape's paint program and zero unchanged shapes.
    let before_unchanged = UNCHANGED_PAINTS.load(Ordering::Relaxed);
    let before_edited = EDITED_PAINTS.load(Ordering::Relaxed);
    scene.update(edited_shape, make_shape(24.0, 120.0, paint_edited));
    let plan = planner.plan(&scene, &runs, SIZE, 1.0, LastLowering::SETTLED);
    planner.commit();
    assert!(matches!(plan, Plan::Regions(_)), "{plan:?}");
    assert_eq!(
        UNCHANGED_PAINTS.load(Ordering::Relaxed) - before_unchanged,
        0,
        "unchanged shapes must not run when another shape is edited"
    );
    assert_eq!(
        EDITED_PAINTS.load(Ordering::Relaxed) - before_edited,
        1,
        "only the edited shape paint program should run"
    );
}

#[test]
fn incremental_planner_matches_full_scan_reference_across_randomized_mutations() {
    use std::sync::Arc;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0
        }
        fn range(&mut self, upper: usize) -> usize {
            (self.next() as usize) % upper
        }
    }

    fn paint_simple(bounds: Rect, _target: Rect, _params: &[f32]) -> Vec<DisplayItem> {
        vec![DisplayItem::Rect {
            bounds,
            radius: 0.0,
            fill: Oklch::WHITE,
            border_width: 0.0,
            border_color: Oklch::TRANSPARENT,
            shadow: None,
        }]
    }

    fn make_item(rng: &mut Rng) -> DisplayItem {
        let x = (rng.range(320) as f32) + 5.0;
        let y = (rng.range(240) as f32) + 5.0;
        let w = 16.0 + (rng.range(24) as f32);
        let h = 14.0 + (rng.range(20) as f32);
        let fill = Oklch::from_srgb8(
            (rng.range(255)) as u8,
            (rng.range(255)) as u8,
            (rng.range(255)) as u8,
            1.0,
        );
        match rng.range(5) {
            0 => DisplayItem::BackdropBlur {
                bounds: Rect { x, y, w, h },
                radius: 4.0,
            },
            1 => {
                let bounds = Rect { x, y, w, h };
                DisplayItem::Shape {
                    bounds,
                    damage: bounds,
                    program: Arc::new(aqua_core::shape::ShapeProgram {
                        name: "parity.shape".into(),
                        parameters: Arc::from([]),
                        paint: paint_simple,
                    }),
                    target: bounds,
                    transition: aqua_core::shape::ShapeTransition {
                        duration: std::time::Duration::from_millis(200),
                        easing: [0.0, 0.0, 1.0, 1.0],
                        vertical_reveal: false,
                    },
                }
            }
            _ => DisplayItem::Rect {
                bounds: Rect { x, y, w, h },
                radius: 0.0,
                fill,
                border_width: 0.0,
                border_color: Oklch::TRANSPARENT,
                shadow: None,
            },
        }
    }

    let mut rng = Rng(0x5eed_cafe_1234_5678);
    let mut scene = Scene::new();
    let runs = SharedRuns::new();
    let mut nodes: Vec<NodeId> = Vec::new();
    let group_push = scene.insert(DisplayItem::PushTransform(Transform2D::translate(8.0, 4.0)));
    for _ in 0..10 {
        nodes.push(scene.insert(make_item(&mut rng)));
    }
    scene.insert(DisplayItem::PopTransform);
    for _ in 0..14 {
        nodes.push(scene.insert(make_item(&mut rng)));
    }

    let mut incremental = DamagePlanner::new();
    let mut reference = DamagePlanner::new();
    let mut scale = 1.0_f32;

    let probe = Rect {
        x: 40.0,
        y: 40.0,
        w: 120.0,
        h: 90.0,
    };

    for step in 0..200 {
        match rng.range(10) {
            0..=3 if !nodes.is_empty() => {
                let id = nodes[rng.range(nodes.len())];
                scene.update(id, make_item(&mut rng));
            }
            4..=5 if !nodes.is_empty() => {
                let id = nodes[rng.range(nodes.len())];
                let fill = Oklch::from_srgb8(
                    (rng.range(255)) as u8,
                    (rng.range(255)) as u8,
                    (rng.range(255)) as u8,
                    1.0,
                );
                scene.update_fill(id, fill);
            }
            6 => {
                let id = scene.insert(make_item(&mut rng));
                nodes.push(id);
            }
            7 if nodes.len() > 4 => {
                let idx = rng.range(nodes.len());
                let id = nodes.swap_remove(idx);
                scene.remove(id);
            }
            8 => {
                // Reorder top-level items or translate the group.
                if rng.range(2) == 0 {
                    let dx = (rng.range(30) as f32) - 15.0;
                    let dy = (rng.range(30) as f32) - 15.0;
                    scene.update(
                        group_push,
                        DisplayItem::PushTransform(Transform2D::translate(dx, dy)),
                    );
                } else {
                    let mut order: Vec<NodeId> = scene.ordered().map(|(id, _)| id).collect();
                    if order.len() > 2 {
                        let last = order.len() - 1;
                        order.swap(last, last - 1);
                        scene.set_order(&order);
                    }
                }
            }
            _ => {
                // Occasionally change scale or invalidate both planners.
                if step % 37 == 0 {
                    scale = if (scale - 1.0).abs() < 0.1 { 1.5 } else { 1.0 };
                } else if step % 53 == 0 {
                    incremental.invalidate();
                    reference.invalidate();
                }
            }
        }

        let inc_plan = incremental.plan(&scene, &runs, SIZE, scale, LastLowering::SETTLED);
        let ref_plan = reference.plan(
            &scene,
            &runs,
            SIZE,
            scale,
            LastLowering {
                settled: false,
                ..LastLowering::SETTLED
            },
        );
        let normalize = |plan: Plan| match plan {
            Plan::Full => Plan::Full,
            Plan::Regions(mut rects) => {
                rects.sort_by(|a, b| {
                    a.x.total_cmp(&b.x)
                        .then_with(|| a.y.total_cmp(&b.y))
                        .then_with(|| a.w.total_cmp(&b.w))
                        .then_with(|| a.h.total_cmp(&b.h))
                });
                Plan::Regions(rects)
            }
        };
        assert_eq!(
            normalize(inc_plan),
            normalize(ref_plan),
            "plan mismatch at step {step}"
        );
        assert_eq!(
            incremental.repaint_bounds(probe),
            reference.repaint_bounds(probe),
            "repaint_bounds mismatch at step {step}"
        );

        // Exercise uncommitted frames ~15% of the time.
        if rng.range(7) != 0 {
            incremental.commit();
            reference.commit();
        }
    }
}

#[test]
fn motion_that_cannot_change_damages_nothing_once_settled() {
    let mut rig = rig();
    for push in [
        DisplayItem::PushQuadPulse(aqua_core::scene::QuadPulse {
            start_ms: 0,
            period_ms: 0,
            min_opacity: 0.4,
        }),
        DisplayItem::PushQuadPulse(aqua_core::scene::QuadPulse {
            start_ms: 0,
            period_ms: 1600,
            min_opacity: 1.0,
        }),
    ] {
        rig.scene.insert(push);
        rig.scene.insert(quad(300.0, 200.0));
        rig.scene.insert(DisplayItem::PopQuadPulse);
    }
    rig.scene
        .insert(DisplayItem::PushSpin(aqua_core::scene::Spin {
            center: aqua_core::Point::new(110.0, 210.0),
            period_ms: 0,
        }));
    rig.scene.insert(quad(100.0, 200.0));
    rig.scene.insert(DisplayItem::PopSpin);
    settle(&mut rig, 1.0);
    assert_eq!(
        settle(&mut rig, 1.0),
        Plan::Regions(vec![Rect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0
        }])
    );
}

#[test]
fn under_reduced_motion_pulses_spinners_and_shimmers_damage_nothing_once_settled() {
    let mut rig = rig();
    rig.scene.insert(pulse());
    rig.scene.insert(quad(300.0, 200.0));
    rig.scene.insert(DisplayItem::PopQuadPulse);
    spinning_square(&mut rig);
    let still = LastLowering {
        motion: aqua::render::damage::Motion::Reduced,
        ..LastLowering::SETTLED
    };
    rig.planner.plan(&rig.scene, &rig.runs, SIZE, 1.0, still);
    rig.planner.commit();
    let plan = rig.planner.plan(&rig.scene, &rig.runs, SIZE, 1.0, still);
    assert_eq!(
        plan,
        Plan::Regions(vec![Rect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0
        }])
    );
}

#[test]
fn an_icon_inside_a_pulse_keeps_damaging_across_unchanged_frames() {
    let icon = Rect {
        x: 100.0,
        y: 100.0,
        w: 16.0,
        h: 16.0,
    };
    let mut scene = Scene::new();
    scene.insert(DisplayItem::PushQuadPulse(aqua_core::scene::QuadPulse {
        start_ms: 0,
        period_ms: 1000,
        min_opacity: 0.4,
    }));
    scene.insert(DisplayItem::SvgMask {
        bounds: icon,
        source: "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 8 8\"><rect width=\"8\" height=\"8\"/></svg>".into(),
        tint: None,
        opacity: 1.0,
    });
    scene.insert(DisplayItem::PopQuadPulse);
    scene.insert(block(300.0, 200.0));
    let runs = SharedRuns::new();
    let mut planner = DamagePlanner::new();
    planner.plan(&scene, &runs, SIZE, 1.0, LastLowering::SETTLED);
    planner.commit();
    let unchanged = planner.plan(&scene, &runs, SIZE, 1.0, LastLowering::SETTLED);
    assert!(covers(&unchanged, icon), "{unchanged:?}");
}
