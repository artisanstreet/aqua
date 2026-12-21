use aqua_core::{NodeId, Point, Size, Transform2D};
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

fn clipped_container(container: Paint, child_size: f32) -> (UiTree, NodeId) {
    let mut tree = UiTree::new();
    let root = tree.mount_spec(
        NodeSpec::new(NodeKind::Box(BoxContent::default()), bounds(100.0, 100.0)).child(
            NodeSpec::new(
                NodeKind::Box(BoxContent::default()),
                bounds(child_size, child_size),
            ),
        ),
    );
    let child = tree.get(root).unwrap().children[0];
    tree.compute_layout(Size::new(300.0, 300.0), &NaiveMeasurer)
        .unwrap();
    tree.set_paint(root, container);
    (tree, child)
}

#[test]
fn rounded_clips_reject_presses_in_their_cut_corners() {
    let (tree, child) = clipped_container(
        Paint {
            clip: true,
            radius: aqua_ui::style::Radius::Pct(30.0),
            ..Default::default()
        },
        100.0,
    );
    assert_eq!(hit_test(&tree, Point::new(3.0, 3.0)), None);
    assert_eq!(hit_test(&tree, Point::new(97.0, 97.0)), None);
    assert_eq!(hit_test(&tree, Point::new(3.0, 50.0)), Some(child));
    assert_eq!(hit_test(&tree, Point::new(50.0, 50.0)), Some(child));
}

#[test]
fn rounded_nodes_are_not_hit_outside_their_corners() {
    let mut tree = UiTree::new();
    let root = tree.mount_spec(NodeSpec::new(
        NodeKind::Box(BoxContent::default()),
        bounds(100.0, 40.0),
    ));
    tree.compute_layout(Size::new(300.0, 300.0), &NaiveMeasurer)
        .unwrap();
    tree.set_paint(
        root,
        Paint {
            corners: Some(aqua_core::CornerRadii {
                top_left: 0.0,
                top_right: 20.0,
                bottom_right: 0.0,
                bottom_left: 0.0,
            }),
            ..Default::default()
        },
    );
    assert_eq!(hit_test(&tree, Point::new(1.0, 1.0)), Some(root));
    assert_eq!(hit_test(&tree, Point::new(99.0, 1.0)), None);
    assert_eq!(hit_test(&tree, Point::new(99.0, 39.0)), Some(root));
}

#[test]
fn clip_paths_bound_hits_to_their_outline() {
    use aqua_core::vector::PathCommand;
    let triangle = aqua_ui::style::ClipPath {
        size: Size::new(10.0, 10.0),
        commands: vec![
            PathCommand::Move(Point::new(0.0, 0.0)),
            PathCommand::Line(Point::new(10.0, 0.0)),
            PathCommand::Line(Point::new(0.0, 10.0)),
        ]
        .into(),
    };
    let (tree, child) = clipped_container(
        Paint {
            clip: true,
            clip_path: Some(triangle),
            ..Default::default()
        },
        100.0,
    );
    assert_eq!(hit_test(&tree, Point::new(20.0, 20.0)), Some(child));
    assert_eq!(hit_test(&tree, Point::new(80.0, 80.0)), None);

    let circle = aqua_ui::style::ClipPath {
        size: Size::new(2.0, 2.0),
        commands: vec![
            PathCommand::Move(Point::new(1.0, 0.0)),
            PathCommand::Arc {
                radii: Point::new(1.0, 1.0),
                rotation_radians: 0.0,
                large: false,
                sweep: true,
                to: Point::new(1.0, 2.0),
            },
            PathCommand::Arc {
                radii: Point::new(1.0, 1.0),
                rotation_radians: 0.0,
                large: false,
                sweep: true,
                to: Point::new(1.0, 0.0),
            },
            PathCommand::Close,
        ]
        .into(),
    };
    let (tree, child) = clipped_container(
        Paint {
            clip: true,
            clip_path: Some(circle),
            ..Default::default()
        },
        100.0,
    );
    assert_eq!(hit_test(&tree, Point::new(50.0, 50.0)), Some(child));
    assert_eq!(hit_test(&tree, Point::new(95.0, 50.0)), Some(child));
    assert_eq!(hit_test(&tree, Point::new(8.0, 8.0)), None);
    assert_eq!(hit_test(&tree, Point::new(92.0, 92.0)), None);
}

#[test]
fn rotated_clips_reject_points_inside_their_bounding_box_only() {
    let (tree, child) = clipped_container(
        Paint {
            clip: true,
            transform: Some(Transform2D::rotate(std::f32::consts::FRAC_PI_4)),
            ..Default::default()
        },
        200.0,
    );
    assert_eq!(hit_test(&tree, Point::new(0.0, 70.0)), Some(child));
    assert_eq!(hit_test(&tree, Point::new(53.0, 95.5)), None);
}

#[test]
fn tabbing_scrolls_each_newly_focused_node_into_its_scroller() {
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
    let runtime = aqua_reactive::Runtime::new();
    let mut tree = UiTree::new();
    let mut view = aqua_ui::binding::View::new(runtime.create_scope(), tree.command_sink());
    let rows = (0..10).map(|row| {
        aqua_ui::element::Container::new()
            .style(
                aqua_ui::style::Style::new()
                    .height(aqua_ui::style::px(40.0))
                    .flex_shrink(0.0),
            )
            .build()
            .focusable(true)
            .with_key(row)
    });
    let scroller = view
        .set_content(
            &mut tree,
            vec![aqua_ui::element::Scroll::new()
                .style(
                    aqua_ui::style::Style::new()
                        .axis(aqua_ui::style::Axis::Column)
                        .width(aqua_ui::style::px(200.0))
                        .height(aqua_ui::style::px(100.0)),
                )
                .children(rows)
                .build()],
        )
        .unwrap()[0];
    view.compute_layout(&mut tree, Size::new(200.0, 100.0), &NaiveMeasurer)
        .unwrap();
    let viewport = tree.visual_rect(scroller).unwrap();
    let tab = |tree: &mut UiTree, modifiers| {
        aqua_ui::events::dispatch_input(
            tree,
            &InputEvent::KeyDown(KeyEvent {
                key: Key::Named(NamedKey::Tab),
                modifiers,
                repeat: false,
            }),
        );
    };
    for _ in 0..10 {
        tab(&mut tree, Modifiers::NONE);
        let focused = tree.visual_rect(tree.focused().unwrap()).unwrap();
        assert!(focused.y >= viewport.y && focused.bottom() <= viewport.bottom());
    }
    assert_eq!(tree.scroll_offset(scroller), Some(Point::new(0.0, 300.0)));
    for _ in 0..9 {
        tab(&mut tree, Modifiers::SHIFT);
    }
    assert_eq!(tree.scroll_offset(scroller), Some(Point::new(0.0, 0.0)));
}
