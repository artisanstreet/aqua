use aqua_core::{Point, Size, Transform2D};
use aqua_ui::events::hit_test;
use aqua_ui::input::local_position;
use aqua_ui::layout::NaiveMeasurer;
use aqua_ui::style::{LayoutStyle, Length, Paint};
use aqua_ui::tree::{BoxContent, NodeKind, NodeSpec, ScrollContent, UiTree};

fn bounds(width: f32, height: f32) -> LayoutStyle {
    LayoutStyle {
        width: aqua_ui::style::Extent::Length(Length::Px(width)),
        height: aqua_ui::style::Extent::Length(Length::Px(height)),
        flex_shrink: 0.0,
        ..Default::default()
    }
}

fn transformed(transform: Transform2D) -> Paint {
    Paint {
        transform: Some(transform),
        ..Default::default()
    }
}

#[test]
fn stationary_pointer_retargets_after_layout_portal_and_visibility_changes() {
    let mut tree = UiTree::new();
    let item = || NodeSpec::new(NodeKind::Box(BoxContent::default()), bounds(50.0, 50.0));
    let root = tree.mount_spec(
        NodeSpec::new(NodeKind::Box(BoxContent::default()), LayoutStyle::default())
            .child(item())
            .child(item()),
    );
    let first = tree.get(root).unwrap().children[0];
    let last = tree.get(root).unwrap().children[1];
    let at = Point::new(60.0, 20.0);
    let viewport = Size::new(200.0, 80.0);
    tree.compute_layout(viewport, &NaiveMeasurer).unwrap();
    assert_eq!(hit_test(&tree, at), Some(last));
    tree.set_style(first, bounds(70.0, 50.0));
    assert_eq!(hit_test(&tree, at), Some(last));
    tree.compute_layout(viewport, &NaiveMeasurer).unwrap();
    assert_eq!(hit_test(&tree, at), Some(first));
    tree.set_paint(last, transformed(Transform2D::translate(-40.0, 0.0)));
    assert_eq!(hit_test(&tree, at), Some(last));
    assert!(tree.mark_portal(first));
    assert_eq!(hit_test(&tree, at), Some(first));
    tree.set_hit_test_excluded(first, true);
    assert_eq!(hit_test(&tree, at), Some(last));
    tree.remove(last);
    assert_eq!(hit_test(&tree, at), Some(root));
    tree.set_hit_test_excluded(first, false);
    assert_eq!(hit_test(&tree, at), Some(first));
}

#[test]
fn scrolling_applies_before_ancestor_transforms_and_portals_restart_in_window_space() {
    let mut tree = UiTree::new();
    let target = NodeSpec::new(NodeKind::Box(BoxContent::default()), bounds(40.0, 60.0));
    let body = NodeSpec::new(NodeKind::Box(BoxContent::default()), bounds(100.0, 300.0));
    let scroller = NodeSpec::new(
        NodeKind::Scroll(ScrollContent::default()),
        bounds(100.0, 100.0),
    );
    let root = tree.mount_spec(scroller.child(body.child(target)));
    let body = tree.get(root).unwrap().children[0];
    let target = tree.get(body).unwrap().children[0];
    tree.compute_layout(Size::new(240.0, 200.0), &NaiveMeasurer)
        .unwrap();
    tree.set_paint(root, transformed(Transform2D::translate(20.0, 10.0)));
    tree.set_paint(body, transformed(Transform2D::scale(1.5, 1.5)));
    assert!(tree.scroll_to(root, Point::new(0.0, 30.0)));
    let at = Point::new(50.0, 40.0);
    assert_eq!(
        local_position(&tree, target, at),
        Some(Point::new(20.0, 40.0))
    );
    assert_eq!(hit_test(&tree, at), Some(target));
    assert_eq!(hit_test(&tree, Point::new(50.0, 8.0)), None);
    assert_eq!(hit_test(&tree, Point::new(50.0, 80.0)), Some(body));
    assert!(tree.mark_portal(target));
    assert_eq!(hit_test(&tree, Point::new(5.0, 5.0)), Some(target));
    assert_eq!(hit_test(&tree, at), Some(body));
    tree.set_hit_test_excluded(body, true);
    assert_eq!(hit_test(&tree, Point::new(5.0, 5.0)), None);
    assert_eq!(hit_test(&tree, at), Some(root));
}

#[test]
fn overflowing_children_remain_reachable_until_clipped_or_collapsed() {
    let mut tree = UiTree::new();
    let item = || NodeSpec::new(NodeKind::Box(BoxContent::default()), bounds(40.0, 40.0));
    let root = tree.mount_spec(item().child(item()));
    let child = tree.get(root).unwrap().children[0];
    tree.compute_layout(Size::new(200.0, 100.0), &NaiveMeasurer)
        .unwrap();
    tree.set_paint(child, transformed(Transform2D::translate(50.0, 0.0)));
    let outside = Point::new(60.0, 20.0);
    assert_eq!(hit_test(&tree, outside), Some(child));
    tree.set_paint(
        root,
        Paint {
            clip: true,
            ..Default::default()
        },
    );
    assert_eq!(hit_test(&tree, outside), None);
    tree.set_paint(child, transformed(Transform2D::scale(0.0, 1.0)));
    assert_eq!(hit_test(&tree, Point::new(0.0, 10.0)), Some(root));
}
