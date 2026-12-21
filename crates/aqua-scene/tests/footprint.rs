use aqua_core::geometry::Transform2D;
use aqua_core::Oklch;
use aqua_scene::scene::{DisplayItem, NodeId, Rect, Scene, TextRun};
use aqua_scene::{DamageSet, DamageTracker, Footprints, TextExtent};

fn quad(x: f32, y: f32) -> DisplayItem {
    DisplayItem::Rect {
        bounds: Rect {
            x,
            y,
            w: 10.0,
            h: 10.0,
        },
        radius: 0.0,
        fill: Oklch::from_hex("#ff0000").unwrap(),
        border_width: 0.0,
        border_color: Oklch::TRANSPARENT,
        shadow: None,
    }
}

fn no_ink(_: &TextRun) -> Option<TextExtent> {
    None
}

fn damage(before: &Footprints, after: &Footprints) -> DamageSet {
    let mut tracker = DamageTracker::new(1.0);
    tracker.set_frame_size(400.0, 300.0);
    tracker.record_scene_diff(before, after);
    tracker.take()
}

fn covers(set: &DamageSet, rect: Rect) -> bool {
    set.full
        || set.damage.iter().any(|d| {
            d.x <= rect.x
                && d.y <= rect.y
                && d.right() >= rect.right()
                && d.bottom() >= rect.bottom()
        })
}

struct Rig {
    scene: Scene,
    push: NodeId,
    inner: Vec<NodeId>,
}

fn rig(count: usize) -> Rig {
    let mut scene = Scene::new();
    let push = scene.insert(DisplayItem::PushTransform(Transform2D::translate(0.0, 0.0)));
    let inner = (0..count)
        .map(|i| scene.insert(quad(i as f32 * 20.0, 10.0)))
        .collect();
    scene.insert(DisplayItem::PopTransform);
    Rig { scene, push, inner }
}

#[test]
fn translating_a_group_damages_old_and_new_extent_once() {
    let mut rig = rig(30);
    let before = Footprints::of_scene(&rig.scene, &no_ink);
    rig.scene.update(
        rig.push,
        DisplayItem::PushTransform(Transform2D::translate(50.0, 20.0)),
    );
    let after = Footprints::of_scene(&rig.scene, &no_ink);
    let set = damage(&before, &after);
    assert!(!set.full);
    assert_eq!(set.damage.len(), 2);
    let old = before.group(rig.push).unwrap();
    let new = after.group(rig.push).unwrap();
    assert_eq!(new.x, old.x + 50.0);
    assert!(covers(&set, old));
    assert!(covers(&set, new));
}

#[test]
fn items_inside_a_translated_group_are_placed_in_group_space() {
    let mut rig = rig(2);
    rig.scene.update(
        rig.push,
        DisplayItem::PushTransform(Transform2D::translate(100.0, 40.0)),
    );
    let footprints = Footprints::of_scene(&rig.scene, &no_ink);
    let placed = footprints.item(rig.inner[1]).unwrap();
    assert_eq!((placed.x, placed.y), (120.0, 50.0));
}

#[test]
fn changing_one_item_in_a_group_damages_only_its_translated_rect() {
    let mut rig = rig(3);
    rig.scene.update(
        rig.push,
        DisplayItem::PushTransform(Transform2D::translate(100.0, 40.0)),
    );
    let before = Footprints::of_scene(&rig.scene, &no_ink);
    rig.scene.update(rig.inner[1], quad(25.0, 10.0));
    let after = Footprints::of_scene(&rig.scene, &no_ink);
    let set = damage(&before, &after);
    assert!(!set.full);
    assert!(covers(&set, before.item(rig.inner[1]).unwrap()));
    assert!(covers(&set, after.item(rig.inner[1]).unwrap()));
    let bounds = set.bounding_box().unwrap();
    assert!(bounds.w < 40.0, "item-level, not group-level: {bounds:?}");
}

#[test]
fn nested_group_motion_propagates_to_the_outer_extent() {
    let mut scene = Scene::new();
    scene.insert(DisplayItem::PushTransform(Transform2D::translate(
        10.0, 0.0,
    )));
    let inner = scene.insert(DisplayItem::PushTransform(Transform2D::translate(0.0, 0.0)));
    scene.insert(quad(0.0, 0.0));
    scene.insert(DisplayItem::PopTransform);
    scene.insert(DisplayItem::PopTransform);
    let before = Footprints::of_scene(&scene, &no_ink);
    scene.update(
        inner,
        DisplayItem::PushTransform(Transform2D::translate(0.0, 80.0)),
    );
    let after = Footprints::of_scene(&scene, &no_ink);
    let set = damage(&before, &after);
    assert!(!set.full);
    assert!(covers(&set, before.group(inner).unwrap()));
    assert!(covers(&set, after.group(inner).unwrap()));
    assert_eq!(after.group(inner).unwrap().y, 80.0);
}

#[test]
fn moving_an_empty_group_damages_nothing() {
    let rig = rig(0);
    let before = Footprints::of_scene(&rig.scene, &no_ink);
    let mut scene = rig.scene;
    scene.update(
        rig.push,
        DisplayItem::PushTransform(Transform2D::translate(0.0, -28.0)),
    );
    let after = Footprints::of_scene(&scene, &no_ink);
    let set = damage(&before, &after);
    assert!(!set.full, "{set:?}");
    assert!(set.damage.is_empty(), "{:?}", set.damage);
}

#[test]
fn removing_a_group_damages_its_old_extent() {
    let rig = rig(2);
    let before = Footprints::of_scene(&rig.scene, &no_ink);
    let after = Footprints::of_scene(&Scene::new(), &no_ink);
    let set = damage(&before, &after);
    assert!(!set.full);
    assert!(covers(&set, before.group(rig.push).unwrap()));
}

#[test]
fn unchanged_scene_is_clean() {
    let rig = rig(4);
    let a = Footprints::of_scene(&rig.scene, &no_ink);
    let b = Footprints::of_scene(&rig.scene, &no_ink);
    assert!(damage(&a, &b).is_clean());
}

fn text(x: f32, revision: u64) -> DisplayItem {
    DisplayItem::Text {
        gradient: None,
        at: [x, 0.0],
        run: TextRun { id: 1, revision },
        color: Oklch::from_hex("#ff0000").unwrap(),
        opacity: 1.0,
    }
}

fn line(_: &TextRun) -> Option<TextExtent> {
    Some(TextExtent(Rect {
        x: 0.0,
        y: 0.0,
        w: 60.0,
        h: 14.0,
    }))
}

#[test]
fn text_awaiting_layout_damages_only_where_it_was_and_where_it_lands() {
    let mut scene = Scene::new();
    let item = scene.insert(text(0.0, 1));
    scene.insert(quad(300.0, 200.0));
    let laid = Footprints::of_scene(&scene, &line);
    scene.update(item, text(4.0, 2));
    let waiting = Footprints::of_scene(&scene, &no_ink);
    assert!(waiting.awaits_text());
    let erased = damage(&laid, &waiting);
    assert!(!erased.full, "{erased:?}");
    assert!(covers(&erased, laid.item(item).unwrap()));
    let shown = Footprints::of_scene(&scene, &line);
    assert!(!shown.awaits_text());
    let drawn = damage(&waiting, &shown);
    assert!(!drawn.full, "{drawn:?}");
    assert!(covers(&drawn, shown.item(item).unwrap()));
    assert!(drawn.bounding_box().unwrap().w < 100.0, "{drawn:?}");
}

#[test]
fn scrolling_inside_a_clip_damages_only_the_visible_viewport() {
    let viewport = Rect {
        x: 20.0,
        y: 30.0,
        w: 100.0,
        h: 80.0,
    };
    let mut scene = Scene::new();
    scene.insert(DisplayItem::PushClip {
        bounds: viewport,
        radius: 0.0,
    });
    let scroll = scene.insert(DisplayItem::PushTransform(Transform2D::translate(0.0, 0.0)));
    for row in 0..200 {
        scene.insert(quad(30.0, 30.0 + row as f32 * 20.0));
    }
    scene.insert(DisplayItem::PopTransform);
    scene.insert(DisplayItem::PopClip);
    scene.insert(quad(300.0, 250.0));
    let before = Footprints::of_scene(&scene, &no_ink);
    scene.update(
        scroll,
        DisplayItem::PushTransform(Transform2D::translate(0.0, -45.0)),
    );
    let after = Footprints::of_scene(&scene, &no_ink);
    let set = damage(&before, &after);
    assert!(!set.full, "{set:?}");
    assert!(covers(
        &set,
        viewport.intersect(Rect {
            x: 30.0,
            y: 30.0,
            w: 10.0,
            h: 80.0
        })
    ));
    let bound = set.bounding_box().unwrap();
    assert!(
        bound.x >= viewport.x && bound.bottom() <= viewport.bottom(),
        "{bound:?}"
    );
}

#[test]
fn a_changed_clip_replans_its_children_from_scratch() {
    let mut scene = Scene::new();
    let clip = scene.insert(DisplayItem::PushClip {
        bounds: Rect {
            x: 0.0,
            y: 0.0,
            w: 50.0,
            h: 50.0,
        },
        radius: 0.0,
    });
    scene.insert(quad(60.0, 10.0));
    scene.insert(DisplayItem::PopClip);
    let committed = Footprints::of_scene(&scene, &no_ink);
    let revision = scene.revision();
    scene.update(
        clip,
        DisplayItem::PushClip {
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                w: 100.0,
                h: 50.0,
            },
            radius: 0.0,
        },
    );
    let mut dirty = Vec::new();
    scene.changed_since(revision, |pos| dirty.push(pos));
    assert!(committed
        .prepare_patch(&scene, &dirty, &mut |run| no_ink(run))
        .is_none());
    let set = damage(&committed, &Footprints::of_scene(&scene, &no_ink));
    assert!(covers(
        &set,
        Rect {
            x: 60.0,
            y: 10.0,
            w: 10.0,
            h: 10.0
        }
    ));
}

#[test]
fn every_copy_of_a_text_run_is_placed_at_its_own_origin() {
    let run = TextRun { id: 7, revision: 1 };
    let text = |x: f32, y: f32| DisplayItem::Text {
        gradient: None,
        at: [x, y],
        run: run.clone(),
        color: Oklch::WHITE,
        opacity: 1.0,
    };
    let mut scene = Scene::new();
    scene.insert(DisplayItem::PushTransform(Transform2D::translate(5.0, 7.0)));
    let near = scene.insert(text(10.0, 20.0));
    let far = scene.insert(text(300.0, 200.0));
    scene.insert(DisplayItem::PopTransform);
    let extent = |_: &TextRun| {
        Some(TextExtent(Rect {
            x: -2.0,
            y: -3.0,
            w: 50.0,
            h: 20.0,
        }))
    };
    let footprints = Footprints::of_scene(&scene, &extent);
    let near = footprints.item(near).unwrap();
    let far = footprints.item(far).unwrap();
    assert_eq!((near.x, near.y, near.w, near.h), (13.0, 24.0, 50.0, 20.0));
    assert_eq!((far.x, far.y, far.w, far.h), (303.0, 204.0, 50.0, 20.0));
}

fn faded(content: DisplayItem) -> (Scene, NodeId) {
    let mut scene = Scene::new();
    let fade = scene.insert(DisplayItem::PushOpacity(0.0));
    scene.insert(content);
    scene.insert(DisplayItem::PopOpacity);
    (scene, fade)
}

#[test]
fn fading_in_an_svg_repaints_all_of_it() {
    let face = Rect {
        x: 120.0,
        y: 60.0,
        w: 84.0,
        h: 34.0,
    };
    let (mut scene, fade) = faded(DisplayItem::SvgMask {
        bounds: face,
        source: std::sync::Arc::from("<svg/>"),
        tint: None,
        opacity: 1.0,
    });
    let before = Footprints::of_scene(&scene, &no_ink);
    scene.update(fade, DisplayItem::PushOpacity(1.0));
    let after = Footprints::of_scene(&scene, &no_ink);
    let set = damage(&before, &after);
    assert!(!set.full, "{set:?}");
    assert!(covers(&set, face), "{:?}", set.damage);
}

#[test]
fn incremental_patch_updates_leaf_and_lazily_recomputes_dirty_group_extent() {
    let mut rig = rig(3);
    rig.scene.update(
        rig.push,
        DisplayItem::PushTransform(Transform2D::translate(50.0, 20.0)),
    );
    let mut committed = Footprints::of_scene(&rig.scene, &no_ink);
    let rev = rig.scene.revision();

    // Move a leaf inside the group further right so the group's extent expands.
    rig.scene.update(rig.inner[2], quad(120.0, 10.0));
    let mut dirty = Vec::new();
    assert!(rig.scene.changed_since(rev, |pos| dirty.push(pos)));
    let patch = committed
        .prepare_patch(&rig.scene, &dirty, &mut |run| no_ink(run))
        .expect("leaf update inside closed group is incrementally patchable");

    let mut tracker = DamageTracker::new(1.0);
    tracker.set_frame_size(400.0, 300.0);
    tracker.record_patch(&patch);
    let inc_set = tracker.take();

    let fresh = Footprints::of_scene(&rig.scene, &no_ink);
    let full_set = damage(&committed, &fresh);
    assert_eq!(inc_set.full, full_set.full);
    assert_eq!(inc_set.bounding_box(), full_set.bounding_box());

    // Applying the patch marks the group dirty; querying group() recomputes the exact extent.
    committed.apply_patch(patch);
    assert_eq!(committed.item(rig.inner[2]), fresh.item(rig.inner[2]));
    assert_eq!(committed.group(rig.push), fresh.group(rig.push));

    // A subsequent group translation diffing against `committed` must use the recomputed extent.
    rig.scene.update(
        rig.push,
        DisplayItem::PushTransform(Transform2D::translate(10.0, 5.0)),
    );
    let after_move = Footprints::of_scene(&rig.scene, &no_ink);
    let from_patched = damage(&committed, &after_move);
    let from_fresh = damage(&fresh, &after_move);
    assert_eq!(from_patched.full, from_fresh.full);
    assert_eq!(from_patched.bounding_box(), from_fresh.bounding_box());
}
