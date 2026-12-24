use aqua_core::{DisplayItem, NodeId, Oklch, Point, RawId, Role, Size};
use aqua_text::Selection;
use aqua_ui::layout::NaiveMeasurer;
use aqua_ui::style::{Axis, LayoutStyle, Length, Paint};
use aqua_ui::tree::{
    hash_key, ActionEvent, ActionKind, BoxContent, CanvasContent, MediaContent, NodeKind,
    NodeRecord, NodeSemantics, NodeSpec, ScrollContent, TextBacking, TextContent, UiCommand,
    UiTree, ViewportContent,
};

#[test]
fn compact_box_paint_keeps_borrowed_queries_and_clones_consistent() {
    use aqua_core::Oklch;
    use aqua_ui::style::{Border, Paint};
    use aqua_ui::BoxContent;
    let mut content = BoxContent::new(Paint {
        fill: Some(Oklch::BLACK),
        ..Paint::default()
    });
    assert_eq!(content.paint().fill, Some(Oklch::BLACK));
    let snapshot = content.clone();
    content.set_paint(Paint {
        fill: Some(Oklch::WHITE),
        ..Paint::default()
    });
    assert_eq!(snapshot.paint().fill, Some(Oklch::BLACK));
    assert_eq!(content.paint().fill, Some(Oklch::WHITE));
    let mut tree = UiTree::new();
    let node = tree.mount_spec(NodeSpec::new(
        NodeKind::Box(content),
        LayoutStyle::default(),
    ));
    let version = tree.content_version();
    assert!(tree.set_fill(node, Some(Oklch::BLACK)));
    assert!(tree.content_version() > version);
    assert_eq!(tree.get(node).unwrap().paint().fill, Some(Oklch::BLACK));
    let version = tree.content_version();
    assert!(!tree.set_fill(node, Some(Oklch::BLACK)));
    assert_eq!(tree.content_version(), version);
    let border = Border {
        width: 2.0,
        color: Oklch::WHITE,
    };
    tree.set_paint(
        node,
        Paint {
            fill: Some(Oklch::BLACK),
            border: Some(border),
            ..Paint::default()
        },
    );
    tree.set_fill(node, None);
    assert_eq!(tree.paint(node).unwrap().border, Some(border));
    tree.set_paint(node, Paint::default());
    assert_eq!(tree.get(node).unwrap().paint(), &Paint::default());
}

#[test]
fn selecting_static_text_clamps_to_graphemes_without_invalidating_content() {
    let mut tree = UiTree::new();
    let node = tree.mount_spec(NodeSpec::new(
        NodeKind::text(TextContent::label("a👩‍💻b")),
        LayoutStyle::default(),
    ));
    tree.compute_layout(Size::new(300.0, 100.0), &NaiveMeasurer)
        .unwrap();
    let version = tree.content_version();
    assert!(tree.set_text_selection(node, Some(Selection::new(3, usize::MAX))));
    let NodeKind::Text(text) = &tree.get(node).unwrap().kind else {
        panic!()
    };
    assert_eq!(text.selection, Some(Selection::new(1, "a👩‍💻b".len())));
    assert_eq!(tree.content_version(), version);
    tree.compute_layout(Size::new(300.0, 100.0), &NaiveMeasurer)
        .unwrap();
    assert!(tree.last_stats().layout_skipped);
}

#[test]
fn selecting_during_composition_restores_displaced_text_and_invalidates_layout() {
    let mut tree = UiTree::new();
    let node = tree.mount_spec(NodeSpec::new(
        NodeKind::text(TextContent::editable("draft", false)),
        LayoutStyle::default(),
    ));
    tree.edit_text(node, |text| {
        let TextBacking::Editable(editor) = &mut text.backing else {
            panic!()
        };
        editor.set_selection(Selection::new(0, 3));
        editor.set_composition("候補", 0..3);
    });
    tree.compute_layout(Size::new(300.0, 100.0), &NaiveMeasurer)
        .unwrap();
    let version = tree.content_version();
    assert!(tree.set_text_selection(node, Some(Selection::caret_at(4))));
    let NodeKind::Text(text) = &tree.get(node).unwrap().kind else {
        panic!()
    };
    let TextBacking::Editable(editor) = &text.backing else {
        panic!()
    };
    assert_eq!(editor.text(), "draft");
    assert!(!editor.is_composing());
    assert_eq!(editor.selection(), Selection::caret_at(4));
    assert!(tree.content_version() > version);
    tree.compute_layout(Size::new(300.0, 100.0), &NaiveMeasurer)
        .unwrap();
    assert!(!tree.last_stats().layout_skipped);
}

#[test]
fn empty_leaf_layout_applies_explicit_dimensions_constraints_and_padding() {
    use aqua_core::Insets;
    use aqua_ui::style::Length;
    use aqua_ui::tree::BoxContent;
    let mut tree = UiTree::new();
    let style = LayoutStyle {
        width: aqua_ui::style::Extent::Length(Length::Px(200.0)),
        height: aqua_ui::style::Extent::Length(Length::Px(100.0)),
        max_width: Length::Px(150.0),
        padding: Insets::uniform(10.0).into(),
        ..LayoutStyle::default()
    };
    let node = tree.mount_spec(NodeSpec::new(NodeKind::Box(BoxContent::default()), style));
    tree.compute_layout(Size::new(500.0, 300.0), &NaiveMeasurer)
        .unwrap();
    assert_eq!(tree.rect(node).unwrap().size(), Size::new(150.0, 100.0));
    let style = LayoutStyle {
        padding: Insets::uniform(10.0).into(),
        ..LayoutStyle::default()
    };
    tree.set_style(node, style);
    tree.compute_layout(Size::new(500.0, 300.0), &NaiveMeasurer)
        .unwrap();
    assert_eq!(tree.rect(node).unwrap().size(), Size::new(20.0, 20.0));
}

#[test]
fn transformed_subtree_culling_uses_visual_geometry_and_portals_paint_above_later_siblings() {
    use aqua_core::{DisplayItem, Oklch, Transform2D};
    use aqua_ui::element::{lower_specs, ui};
    use aqua_ui::style::{px, Axis, Style};
    let element = ui::Container::new()
        .style(
            Style::new()
                .axis(Axis::Row)
                .width(px(100.0))
                .height(px(80.0))
                .clip(true),
        )
        .child(
            ui::Container::new()
                .style(
                    Style::new()
                        .width(px(110.0))
                        .height(px(20.0))
                        .flex_shrink(0.0),
                )
                .build(),
        )
        .child(
            ui::Container::new()
                .style(
                    Style::new()
                        .width(px(20.0))
                        .height(px(20.0))
                        .flex_shrink(0.0)
                        .background(Oklch::WHITE)
                        .transform(Transform2D::translate(-80.0, 0.0)),
                )
                .build(),
        )
        .build();
    let mut tree = UiTree::new();
    let root = tree.mount_spec(lower_specs(&element).unwrap().remove(0));
    let target = tree.get(root).unwrap().children[1];
    tree.compute_layout(Size::new(400.0, 300.0), &NaiveMeasurer)
        .unwrap();
    assert_eq!(tree.visual_rect(target).unwrap().x, 30.0);
    assert!(tree
        .emit_scene()
        .iter()
        .any(|(node, item)| *node == target && matches!(item, DisplayItem::Rect { .. })));
    let mut paint = tree.get(target).unwrap().paint().clone();
    paint.transform = Some(Transform2D::translate(150.0, 0.0));
    tree.set_paint(target, paint);
    assert!(!tree.emit_scene().iter().any(|(node, _)| *node == target));
    let portal = tree
        .insert_spec(
            tree.get(root).unwrap().children[0],
            0,
            lower_specs(
                &ui::Container::new()
                    .style(
                        Style::new()
                            .width(px(30.0))
                            .height(px(30.0))
                            .background(Oklch::WHITE),
                    )
                    .build(),
            )
            .unwrap()
            .remove(0),
        )
        .unwrap();
    tree.mark_portal(portal);
    tree.compute_layout(Size::new(400.0, 300.0), &NaiveMeasurer)
        .unwrap();
    let scene = tree.emit_scene();
    let end_clip = scene
        .iter()
        .position(|(node, item)| *node == root && matches!(item, DisplayItem::PopClip))
        .unwrap();
    let portal_paint = scene
        .iter()
        .position(|(node, item)| *node == portal && matches!(item, DisplayItem::Rect { .. }))
        .unwrap();
    assert!(portal_paint > end_clip);
}

#[test]
fn media_preserves_asset_lease_and_fit_source_then_releases_on_unmount() {
    use aqua_core::image::ImageFit;
    use aqua_core::{DisplayItem, ImageId, ImageRef, Point, RawId, Rect};
    use aqua_ui::element::{lower_specs, ui};
    use aqua_ui::style::{px, Style};
    use std::sync::Arc;
    let lease = Arc::new(());
    let id = ImageId::from_raw(RawId {
        index: 7,
        generation: 2,
    });
    let image = ImageRef::with_lease(id, lease.clone());
    let element = ui::Media::new(image)
        .fit(ImageFit::Cover)
        .position(Point::new(1.0, 0.0))
        .source_rect(Rect::from_edges(0.25, 0.0, 0.75, 1.0))
        .style(Style::new().width(px(100.0)).height(px(50.0)))
        .build();
    let mut tree = UiTree::new();
    let root = tree.mount_spec(lower_specs(&element).unwrap().remove(0));
    drop(element);
    assert_eq!(Arc::strong_count(&lease), 2);
    tree.compute_layout(Size::new(300.0, 200.0), &NaiveMeasurer)
        .unwrap();
    assert!(tree.emit_scene().iter().any(|(node, item)| *node == root && matches!(item, DisplayItem::Image { fit: ImageFit::Cover, position, source, .. } if *position == Point::new(1.0, 0.0) && *source == Rect::from_edges(0.25, 0.0, 0.75, 1.0))));
    tree.remove(root);
    assert_eq!(Arc::strong_count(&lease), 1);
}

#[test]
fn shadow_stack_emits_outer_then_background_then_inset_and_retains_visible_transformed_shadow() {
    use aqua_core::{DisplayItem, Oklch, Transform2D};
    use aqua_ui::element::{lower_specs, ui};
    use aqua_ui::style::{px, Axis, ShadowLayer, Style};
    let outer = ShadowLayer {
        dx: -30.0,
        dy: 0.0,
        blur: 0.0,
        spread: 8.0,
        inset: false,
        color: Oklch::BLACK,
    };
    let inset = ShadowLayer {
        dx: 0.0,
        dy: 1.0,
        blur: 0.0,
        spread: 0.0,
        inset: true,
        color: Oklch::WHITE,
    };
    let element = ui::Container::new()
        .style(
            Style::new()
                .axis(Axis::Row)
                .width(px(100.0))
                .height(px(60.0))
                .clip(true),
        )
        .child(
            ui::Container::new()
                .style(
                    Style::new()
                        .width(px(110.0))
                        .height(px(20.0))
                        .flex_shrink(0.0),
                )
                .build(),
        )
        .child(
            ui::Container::new()
                .style(
                    Style::new()
                        .width(px(20.0))
                        .height(px(20.0))
                        .flex_shrink(0.0)
                        .background(Oklch::WHITE)
                        .transform(Transform2D::translate(5.0, 0.0))
                        .shadows(vec![inset, outer]),
                )
                .build(),
        )
        .build();
    let mut tree = UiTree::new();
    let root = tree.mount_spec(lower_specs(&element).unwrap().remove(0));
    let target = tree.get(root).unwrap().children[1];
    tree.compute_layout(Size::new(400.0, 300.0), &NaiveMeasurer)
        .unwrap();
    let operations: Vec<_> = tree
        .emit_scene()
        .into_iter()
        .filter(|(node, _)| *node == target)
        .map(|(_, item)| item)
        .collect();
    let outer_index = operations
        .iter()
        .position(|item| matches!(item, DisplayItem::Shadow { layer, .. } if *layer == outer))
        .unwrap();
    let fill_index = operations
        .iter()
        .position(|item| matches!(item, DisplayItem::Rect { .. }))
        .unwrap();
    let inset_index = operations
        .iter()
        .position(|item| matches!(item, DisplayItem::Shadow { layer, .. } if *layer == inset))
        .unwrap();
    assert!(outer_index < fill_index && fill_index < inset_index);
}

#[test]
fn mixed_corners_and_edge_border_reach_scene_and_clip() {
    use aqua_core::{CornerRadii, DisplayItem, Insets, Oklch};
    use aqua_ui::element::{lower_specs, ui};
    use aqua_ui::style::{px, Style};
    let corners = CornerRadii {
        top_left: 0.0,
        top_right: 8.0,
        bottom_right: 3.0,
        bottom_left: 1.0,
    };
    let edges = Insets {
        top: 2.0,
        right: 3.0,
        bottom: 0.0,
        left: 0.0,
    };
    let element = ui::Container::new()
        .style(
            Style::new()
                .width(px(40.0))
                .height(px(40.0))
                .background(Oklch::WHITE)
                .corners(corners)
                .border_edges(edges, Oklch::BLACK)
                .border_dashed(true)
                .clip(true),
        )
        .build();
    let mut tree = UiTree::new();
    tree.mount_spec(lower_specs(&element).unwrap().remove(0));
    tree.compute_layout(Size::new(100.0, 100.0), &NaiveMeasurer)
        .unwrap();
    let items = tree.emit_scene();
    assert!(items.iter().any(|(_, item)| matches!(item, DisplayItem::PushRoundedClip { corners: value, .. } if *value == corners)));
    assert!(items.iter().any(|(_, item)| matches!(item, DisplayItem::Quad { corners: value, border_widths, dashed: true, .. } if *value == corners && *border_widths == edges)));
}

#[test]
fn encoded_paint_profile_emits_uniform_quads_and_invalidates_cached_content() {
    use aqua_core::{DisplayItem, Oklch};
    use aqua_ui::element::{lower_specs, ui};
    use aqua_ui::style::{px, Style};
    let element = ui::Container::new()
        .style(
            Style::new()
                .width(px(40.0))
                .height(px(40.0))
                .radius(px(4.0))
                .background(Oklch::WHITE)
                .border_of(0.4, Oklch::BLACK)
                .clip(true),
        )
        .build();
    let mut tree = UiTree::new();
    tree.mount_spec(lower_specs(&element).unwrap().remove(0));
    tree.compute_layout(Size::new(100.0, 100.0), &NaiveMeasurer)
        .unwrap();
    assert!(tree
        .emit_scene()
        .iter()
        .any(|(_, item)| matches!(item, DisplayItem::Rect { .. })));
    let version = tree.content_version();
    tree.set_encoded_paint(true);
    assert!(tree.content_version() > version);
    let items = tree.emit_scene();
    assert!(items
        .iter()
        .any(|(_, item)| matches!(item, DisplayItem::Quad { fill, .. } if *fill == Oklch::WHITE)));
    assert!(items.iter().any(|(_, item)| matches!(item, DisplayItem::Quad { border_widths, .. } if border_widths.top == 0.4)));
    assert!(items.iter().any(|(_, item)| matches!(
        item, DisplayItem::PushRoundedClip { corners, .. }
            if *corners == aqua_core::CornerRadii::uniform(3.6)
    )));
    tree.set_encoded_paint(false);
    assert!(tree
        .emit_scene()
        .iter()
        .any(|(_, item)| matches!(item, DisplayItem::Rect { .. })));
}

#[test]
fn source_shadow_and_border_colors_preserve_layer_order_in_scene() {
    use aqua_core::{BackgroundPaint, DisplayItem, Hsla, Insets};
    use aqua_ui::element::{lower_specs, ui};
    use aqua_ui::style::{px, HslaShadowLayer, Style};
    let color = Hsla {
        h: 0.19,
        s: 0.43,
        l: 0.27,
        a: 0.31,
    };
    let outer = HslaShadowLayer {
        dx: 1.0,
        dy: 2.0,
        blur: 4.0,
        spread: -1.0,
        inset: false,
        color,
    };
    let inset = HslaShadowLayer {
        inset: true,
        ..outer
    };
    let node = ui::Container::new()
        .style(
            Style::new()
                .width(px(20.0))
                .height(px(20.0))
                .hsla_shadows(vec![inset, outer])
                .background_paint(BackgroundPaint::Solid(color))
                .hsla_border(Insets::uniform(1.0), color, false),
        )
        .build();
    let mut tree = UiTree::new();
    tree.mount_spec(lower_specs(&node).unwrap().remove(0));
    tree.compute_layout(Size::new(80.0, 60.0), &NaiveMeasurer)
        .unwrap();
    let items: Vec<_> = tree
        .emit_scene()
        .into_iter()
        .map(|(_, item)| item)
        .collect();
    let position = |predicate: fn(&DisplayItem) -> bool| items.iter().position(predicate).unwrap();
    let outer_at =
        position(|item| matches!(item, DisplayItem::HslaShadow { layer, .. } if !layer.inset));
    let fill_at = position(|item| matches!(item, DisplayItem::BackgroundPaint { .. }));
    let inset_at =
        position(|item| matches!(item, DisplayItem::HslaShadow { layer, .. } if layer.inset));
    let border_at = position(|item| matches!(item, DisplayItem::HslaBorder { .. }));
    assert!(outer_at < fill_at && fill_at < inset_at && inset_at < border_at);
    assert!(
        matches!(&items[border_at], DisplayItem::HslaBorder { color: actual, .. } if *actual == color)
    );
}

#[test]
fn encoded_overflow_mask_insets_only_visible_source_borders() {
    use aqua_core::{CornerRadii, DisplayItem, Hsla, Insets, Rect};
    use aqua_ui::element::{lower_specs, ui};
    use aqua_ui::style::{px, Style};
    let widths = Insets {
        top: 1.0,
        right: 2.0,
        bottom: 3.0,
        left: 4.0,
    };
    let color = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.0,
        a: 1.0,
    };
    let element = ui::Container::new()
        .style(
            Style::new()
                .width(px(40.0))
                .height(px(40.0))
                .radius(px(9.0))
                .hsla_border(widths, color, false)
                .clip(true),
        )
        .build();
    let mut tree = UiTree::new();
    let root = tree.mount_spec(lower_specs(&element).unwrap().remove(0));
    tree.set_encoded_paint(true);
    tree.compute_layout(Size::new(100.0, 100.0), &NaiveMeasurer)
        .unwrap();
    let clip = |tree: &mut UiTree| {
        tree.emit_scene()
            .into_iter()
            .find_map(|(_, item)| match item {
                DisplayItem::PushRoundedClip { bounds, corners } => Some((bounds, corners)),
                _ => None,
            })
    };
    assert_eq!(
        clip(&mut tree),
        Some((
            Rect::from_edges(4.0, 1.0, 38.0, 37.0),
            CornerRadii {
                top_left: 8.0,
                top_right: 8.0,
                bottom_right: 7.0,
                bottom_left: 6.0,
            },
        )),
    );
    tree.set_layout_pixel_scale(Some(1.25));
    tree.compute_layout(Size::new(100.0, 100.0), &NaiveMeasurer)
        .unwrap();
    assert_eq!(
        clip(&mut tree),
        Some((
            Rect::from_edges(4.0, 0.8, 38.4, 36.8),
            CornerRadii {
                top_left: 8.2,
                top_right: 8.2,
                bottom_right: 7.4,
                bottom_left: 5.8,
            },
        )),
    );
    let mut paint = tree.paint(root).unwrap();
    paint.hsla_border.as_mut().unwrap().color.a = 0.0;
    assert!(tree.set_paint(root, paint));
    assert_eq!(
        clip(&mut tree),
        Some((
            Rect::from_edges(0.0, 0.0, 40.0, 40.0),
            CornerRadii::uniform(9.0)
        )),
    );
}

#[test]
fn non_box_paint_round_trips_and_returns_to_default() {
    use aqua_core::Oklch;
    use aqua_ui::style::Paint;
    let mut tree = UiTree::new();
    let node = tree.mount_spec(NodeSpec::new(
        NodeKind::text(TextContent::label("hello")),
        LayoutStyle::default(),
    ));
    assert_eq!(tree.paint(node), Some(Paint::default()));
    assert!(!tree.set_paint(node, Paint::default()));
    let painted = Paint {
        fill: Some(Oklch::BLACK),
        opacity: Some(0.5),
        ..Paint::default()
    };
    assert!(tree.set_paint(node, painted.clone()));
    assert_eq!(tree.paint(node), Some(painted.clone()));
    assert!(!tree.set_paint(node, painted));
    assert!(tree.set_paint(node, Paint::default()));
    assert_eq!(tree.paint(node), Some(Paint::default()));
}

#[test]
fn a_canvas_respecified_in_place_keeps_one_registered_painter() {
    use aqua_ui::tree::{hash_key, CanvasContent};
    use aqua_ui::BoxContent;
    let canvas = |width: f32| {
        let mut spec = NodeSpec::new(
            NodeKind::Canvas(CanvasContent { painter: None }),
            LayoutStyle {
                width: aqua_ui::style::Extent::Length(aqua_ui::style::Length::Px(width)),
                ..LayoutStyle::default()
            },
        );
        spec.key = Some(hash_key("canvas"));
        spec
    };
    let mut tree = UiTree::new();
    let root = tree.mount_spec(NodeSpec::new(
        NodeKind::Box(BoxContent::default()),
        LayoutStyle::default(),
    ));
    for width in 1..=50u8 {
        let ids = tree.sync_children(root, vec![canvas(f32::from(width))]);
        tree.set_canvas_painter(ids[0], Box::new(|_| Vec::new()));
        tree.compute_layout(Size::new(100.0, 100.0), &NaiveMeasurer)
            .expect("the canvas lays out");
    }
    assert_eq!(
        tree.footprint().canvas_painters,
        1,
        "a canvas that keeps its node keeps one painter"
    );
}

#[test]
fn committed_bounds_do_not_survive_cache_reset_or_slot_reuse() {
    use aqua_ui::style::Length;
    use aqua_ui::tree::BoxContent;

    let mut tree = UiTree::new();
    let item = |width| {
        NodeSpec::new(
            NodeKind::Box(BoxContent::default()),
            LayoutStyle {
                width: aqua_ui::style::Extent::Length(Length::Px(width)),
                height: aqua_ui::style::Extent::Length(Length::Px(50.0)),
                ..Default::default()
            },
        )
    };
    let size = Size::new(200.0, 100.0);
    let root = tree.mount_spec(item(160.0).child(item(60.0)));
    let old = tree.get(root).unwrap().children[0];
    tree.compute_layout(size, &NaiveMeasurer).unwrap();
    assert_eq!(tree.rect(old).unwrap().w, 60.0);
    tree.invalidate_layout_cache();
    assert_eq!(tree.rect(old), None);
    tree.compute_layout(size, &NaiveMeasurer).unwrap();
    assert!(tree.remove(old));
    let new = tree.insert_spec(root, 0, item(25.0)).unwrap();
    assert_eq!(tree.rect(new), None);
    tree.compute_layout(size, &NaiveMeasurer).unwrap();
    assert_eq!(tree.rect(old), None);
    assert_eq!(tree.rect(new).unwrap().w, 25.0);
}

#[test]
fn a_scrolled_plain_scroller_keeps_its_visible_content_still_when_content_above_grows() {
    use aqua_core::Point;
    use aqua_ui::style::{Axis, Length};
    use aqua_ui::tree::{BoxContent, ScrollContent};
    let block = |height: f32| LayoutStyle {
        width: aqua_ui::style::Extent::Length(Length::Px(200.0)),
        height: aqua_ui::style::Extent::Length(Length::Px(height)),
        flex_shrink: 0.0,
        ..Default::default()
    };
    let mut tree = UiTree::new();
    let mut spec = NodeSpec::new(
        NodeKind::Scroll(ScrollContent::default()),
        LayoutStyle {
            axis: Axis::Column,
            width: aqua_ui::style::Extent::Length(Length::Px(200.0)),
            height: aqua_ui::style::Extent::Length(Length::Px(100.0)),
            ..Default::default()
        },
    );
    for _ in 0..4 {
        spec = spec.child(NodeSpec::new(
            NodeKind::Box(BoxContent::default()),
            block(100.0),
        ));
    }
    let scroll = tree.mount_spec(spec);
    let viewport = Size::new(200.0, 100.0);
    tree.compute_layout(viewport, &NaiveMeasurer).unwrap();
    let first = tree.get(scroll).unwrap().children[0];
    tree.scroll_to(scroll, Point::new(0.0, 150.0));
    tree.set_style(first, block(160.0));
    tree.compute_layout(viewport, &NaiveMeasurer).unwrap();
    assert_eq!(tree.scroll_offset(scroll), Some(Point::new(0.0, 210.0)));
    tree.set_style(first, block(40.0));
    tree.compute_layout(viewport, &NaiveMeasurer).unwrap();
    assert_eq!(tree.scroll_offset(scroll), Some(Point::new(0.0, 90.0)));
    tree.scroll_to(scroll, Point::ZERO);
    tree.set_style(first, block(100.0));
    tree.compute_layout(viewport, &NaiveMeasurer).unwrap();
    assert_eq!(tree.scroll_offset(scroll), Some(Point::ZERO));
}

#[test]
fn baseline_aligned_row_lines_up_text_of_different_sizes_and_padding() {
    use aqua_ui::element::{lower_specs, ui};
    use aqua_ui::style::{px, Align, Style};
    let label = |text: &str, size: f32, top: f32| {
        ui::Text::new(text)
            .style(
                Style::new()
                    .font_size(size)
                    .padding_insets(aqua_core::Insets {
                        top,
                        ..aqua_core::Insets::default()
                    }),
            )
            .build()
    };
    let element = ui::Container::new()
        .style(
            Style::new()
                .row()
                .width(px(400.0))
                .align(Align::Baseline.into()),
        )
        .child(label("Large", 32.0, 0.0))
        .child(label("small", 12.0, 0.0))
        .child(label("padded", 12.0, 30.0))
        .build();
    let mut tree = UiTree::new();
    let root = tree.mount_spec(lower_specs(&element).unwrap().remove(0));
    tree.compute_layout(Size::new(400.0, 300.0), &NaiveMeasurer)
        .unwrap();
    let children = tree.get(root).unwrap().children.clone();
    let top = |index: usize| tree.rect(children[index]).unwrap().y;
    let large_baseline = top(0) + 32.0 * 0.9;
    assert!((top(1) + 12.0 * 0.9 - large_baseline).abs() < 0.01);
    assert!((top(2) + 30.0 + 12.0 * 0.9 - large_baseline).abs() < 0.01);
}

#[test]
fn percentage_padding_and_radius_resolve_against_layout_instead_of_panicking() {
    use aqua_core::DisplayItem;
    use aqua_ui::element::{lower_specs, ui};
    use aqua_ui::style::{pct, px, Style};
    let element = ui::Container::new()
        .style(Style::new().width(px(400.0)).height(px(200.0)))
        .child(
            ui::Container::new()
                .style(
                    Style::new()
                        .width(px(120.0))
                        .height(px(60.0))
                        .padding(pct(5.0))
                        .radius(pct(50.0))
                        .background(aqua_core::Oklch::WHITE),
                )
                .child(ui::Text::new("label").build())
                .build(),
        )
        .build();
    let mut tree = UiTree::new();
    let root = tree.mount_spec(lower_specs(&element).unwrap().remove(0));
    tree.compute_layout(Size::new(400.0, 200.0), &NaiveMeasurer)
        .unwrap();
    let card = tree.get(root).unwrap().children[0];
    let label = tree.get(card).unwrap().children[0];
    assert_eq!(
        tree.padding(card).unwrap(),
        aqua_core::Insets::uniform(20.0)
    );
    let card_rect = tree.rect(card).unwrap();
    assert_eq!(tree.rect(label).unwrap().x, card_rect.x + 20.0);
    let radius = tree
        .emit_scene()
        .into_iter()
        .find_map(|(node, item)| match item {
            DisplayItem::Rect { radius, .. } if node == card => Some(radius),
            _ => None,
        })
        .unwrap();
    assert_eq!(radius, 30.0);
}

#[test]
fn every_primitive_paints_without_wrapper_nodes() {
    let kinds = [
        NodeKind::text(TextContent::label("painted")),
        NodeKind::Media(MediaContent::default()),
        NodeKind::Scroll(ScrollContent::default()),
        NodeKind::Canvas(CanvasContent::default()),
        NodeKind::Viewport3D(ViewportContent::default()),
    ];
    for kind in kinds {
        let mut tree = UiTree::new();
        let mut spec = NodeSpec::new(
            kind,
            LayoutStyle {
                width: aqua_ui::style::Extent::Length(Length::Px(100.0)),
                height: aqua_ui::style::Extent::Length(Length::Px(40.0)),
                ..Default::default()
            },
        );
        spec.paint = Paint {
            // A border must draw even when there is no background fill.
            border: Some(aqua_ui::style::Border {
                width: 2.0,
                color: Oklch::WHITE,
            }),
            opacity: Some(0.5),
            clip: true,
            radius: aqua_ui::style::Radius::Px(6.0),
            ..Default::default()
        };
        let id = tree.mount_spec(spec);
        tree.compute_layout(Size::new(100.0, 40.0), &NaiveMeasurer)
            .unwrap();
        let ops: Vec<_> = tree.emit_scene().into_iter().map(|(_, op)| op).collect();
        assert_eq!(tree.traverse(), vec![id]);
        assert!(matches!(ops.first(), Some(DisplayItem::PushOpacity(o)) if *o == 0.5));
        assert!(
            matches!(&ops[1], DisplayItem::Rect { fill, border_width, .. }
            if *fill == Oklch::TRANSPARENT && *border_width == 2.0)
        );
        assert!(matches!(&ops[2], DisplayItem::PushClip { radius, .. } if *radius == 6.0));
        assert!(matches!(&ops[ops.len() - 2], DisplayItem::PopClip));
        assert!(matches!(ops.last(), Some(DisplayItem::PopOpacity)));
    }
}

#[test]
fn keyed_paint_update_preserves_editor_and_avoids_layout_invalidation() {
    let mut tree = UiTree::new();
    let field = || {
        NodeSpec::new(
            NodeKind::text(TextContent::editable("draft", false)),
            LayoutStyle {
                width: aqua_ui::style::Extent::Length(Length::Px(100.0)),
                height: aqua_ui::style::Extent::Length(Length::Px(40.0)),
                ..Default::default()
            },
        )
        .keyed(1u64)
    };
    let root = tree.mount_spec(column(vec![field()]));
    let id = tree.get(root).unwrap().children[0];
    tree.compute_layout(Size::new(200.0, 200.0), &NaiveMeasurer)
        .unwrap();
    let paint = Paint {
        fill: Some(Oklch::WHITE),
        ..Default::default()
    };
    let version = tree.content_version();
    assert!(tree.set_paint(id, paint.clone()));
    assert!(!tree.get(id).unwrap().dirty_layout);
    assert!(tree.content_version() > version);
    let version = tree.content_version();
    assert!(!tree.set_paint(id, paint.clone()));
    assert_eq!(tree.content_version(), version);
    let mut updated = field();
    updated.paint = Paint {
        fill: Some(Oklch::BLACK),
        ..Default::default()
    };
    tree.sync_children(root, vec![updated]);
    assert_eq!(tree.get(root).unwrap().children, vec![id]);
    assert_eq!(tree.paint(id).unwrap().fill, Some(Oklch::BLACK));
    assert_eq!(tree.get(id).map(text_of).as_deref(), Some("draft"));
}

#[test]
fn keyed_static_label_restyles_without_text_change() {
    let mut tree = UiTree::new();
    let spec = || {
        NodeSpec::new(
            NodeKind::text(TextContent::label("same")),
            LayoutStyle::default(),
        )
        .keyed(1u64)
    };
    let root = tree.mount_spec(column(vec![spec()]));
    let id = tree.get(root).unwrap().children[0];
    let mut next = spec();
    if let NodeKind::Text(ref mut tc) = next.kind {
        tc.color = Oklch::BLACK;
        tc.font_size = 24.0;
        tc.wrap = true;
    }
    tree.sync_children(root, vec![next]);
    assert_eq!(tree.get(root).unwrap().children, vec![id]);
    let NodeKind::Text(tc) = &tree.get(id).unwrap().kind else {
        panic!("text expected")
    };
    assert_eq!(tc.text(), "same");
    assert_eq!(tc.color, Oklch::BLACK);
    assert_eq!(tc.font_size, 24.0);
    assert!(tc.wrap);
}

fn spec_box(key: u64, label: &str) -> NodeSpec {
    NodeSpec::new(NodeKind::Box(BoxContent::default()), LayoutStyle::default())
        .keyed(key)
        .child(NodeSpec::new(
            NodeKind::text(TextContent::label(label)),
            LayoutStyle::default(),
        ))
}

fn column(children: Vec<NodeSpec>) -> NodeSpec {
    let style = LayoutStyle {
        axis: Axis::Column,
        width: aqua_ui::style::Extent::Length(Length::Px(200.0)),
        height: aqua_ui::style::Extent::Length(Length::Px(200.0)),
        ..Default::default()
    };
    let mut root = NodeSpec::new(NodeKind::Box(BoxContent::default()), style);
    root.children = children;
    root
}

fn box_tree() -> (UiTree, NodeId, NodeId) {
    let mut tree = UiTree::new();
    let root_style = LayoutStyle {
        axis: Axis::Column,
        width: aqua_ui::style::Extent::Length(Length::Px(200.0)),
        height: aqua_ui::style::Extent::Length(Length::Px(200.0)),
        ..Default::default()
    };
    let root = tree.insert(None, NodeKind::Box(BoxContent::default()), root_style);
    let child_style = LayoutStyle {
        width: aqua_ui::style::Extent::Length(Length::Px(50.0)),
        height: aqua_ui::style::Extent::Length(Length::Px(30.0)),
        ..Default::default()
    };
    let child = tree.insert(
        Some(root),
        NodeKind::Box(BoxContent::default()),
        child_style,
    );
    (tree, root, child)
}

#[test]
fn flex_column_layout_commits_rects() {
    let (mut tree, _root, child) = box_tree();
    tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
        .unwrap();
    let r = tree.rect(child).unwrap();
    assert_eq!((r.x, r.y, r.w, r.h), (0.0, 0.0, 50.0, 30.0));
}

#[test]
fn set_text_invalidates_and_remeasures() {
    let mut tree = UiTree::new();
    let root = tree.insert(
        None,
        NodeKind::Box(BoxContent::default()),
        LayoutStyle::default(),
    );
    let text = tree.insert(
        Some(root),
        NodeKind::text(TextContent::label("hi")),
        LayoutStyle::default(),
    );
    tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
        .unwrap();
    let before = tree.rect(text).unwrap();
    assert!(tree.set_text(text, "a much longer line of text"));
    tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
        .unwrap();
    let after = tree.rect(text).unwrap();
    assert!(after.w > before.w, "{before:?} -> {after:?}");
}

#[test]
fn editing_uses_editor_grapheme_safe() {
    let mut tc = TextContent::editable("a🇺🇸b", false);
    assert!(tc.is_editable());
    // Move to end, delete one grapheme: the whole flag goes, not half.
    tc.move_caret(false, false);
    tc.move_caret(false, false);
    tc.move_caret(false, false);
    assert!(tc.delete_backward());
    assert_eq!(tc.text(), "a🇺🇸");
    // Static labels allocate no editor and reject edits.
    let mut label = TextContent::label("hi");
    assert!(!label.is_editable());
    assert!(!label.insert_at_caret("x"));
    assert_eq!(label.text(), "hi");
}

#[test]
fn placeholder_shows_only_when_empty_hides_on_type_restores_on_clear() {
    let mut tc = TextContent::editable("", false);
    tc.placeholder = "Search...".to_string();
    assert!(tc.is_placeholder());
    assert_eq!(tc.display_text(), "Search...");
    assert_eq!(tc.text(), "");
    assert_eq!(tc.caret(), Some(0));
    // Typing hides it; the model holds only real input, no fake content.
    tc.insert_at_caret("a");
    assert!(!tc.is_placeholder());
    assert_eq!(tc.display_text(), "a");
    assert_eq!(tc.text(), "a");
    // Clearing restores it.
    tc.delete_backward();
    assert_eq!(tc.text(), "");
    assert!(tc.is_placeholder());
    assert_eq!(tc.display_text(), "Search...");
}

#[test]
fn placeholder_yields_to_ime_preedit_and_ignores_static() {
    let mut tc = TextContent::editable("", false);
    tc.placeholder = "Search...".to_string();
    // Preedit takes precedence while composing; nothing commits.
    if let TextBacking::Editable(ref mut ed) = tc.backing {
        ed.set_composition("に", 0..3);
    }
    assert!(!tc.is_placeholder());
    assert_eq!(tc.display_text(), "に");
    assert_eq!(tc.text(), "");
    if let TextBacking::Editable(ref mut ed) = tc.backing {
        ed.cancel_composition();
    }
    assert!(tc.is_placeholder());
    // Static labels ignore the field entirely.
    let mut label = TextContent::label("");
    label.placeholder = "ignored".to_string();
    assert!(!label.is_placeholder());
    assert_eq!(label.display_text(), "");
}

#[test]
fn caret_and_revision_tracks_edits() {
    let mut tc = TextContent::editable("hello", false);
    let r0 = tc.revision();
    // Caret starts at 0; move to end, then insert appends.
    tc.move_caret(false, false);
    tc.move_caret(false, false);
    tc.move_caret(false, false);
    tc.move_caret(false, false);
    tc.move_caret(false, false);
    assert!(tc.insert_at_caret("!"));
    assert!(tc.revision() > r0);
    assert_eq!(tc.caret(), Some(6));
    assert_eq!(tc.text(), "hello!");
}

#[test]
fn remove_drops_subtree_and_stale_handles_fail() {
    let (mut tree, root, child) = box_tree();
    assert!(tree.remove(child));
    assert!(tree.get(child).is_none());
    assert_eq!(tree.get(root).unwrap().children.len(), 0);
    assert!(!tree.remove(child));
}

#[test]
fn scroll_emits_clip_ops() {
    let mut tree = UiTree::new();
    let rs = LayoutStyle {
        width: aqua_ui::style::Extent::Length(Length::Px(100.0)),
        height: aqua_ui::style::Extent::Length(Length::Px(100.0)),
        ..Default::default()
    };
    let root = tree.insert(
        None,
        NodeKind::Scroll(ScrollContent {
            offset: Point::new(0.0, 0.0),
        }),
        rs,
    );
    let cs = LayoutStyle {
        width: aqua_ui::style::Extent::Length(Length::Px(100.0)),
        height: aqua_ui::style::Extent::Length(Length::Px(400.0)),
        ..Default::default()
    };
    tree.insert(Some(root), NodeKind::Box(BoxContent::default()), cs);
    tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
        .unwrap();
    let ops: Vec<_> = tree.emit_scene().into_iter().map(|(_, op)| op).collect();
    assert!(matches!(ops[0], DisplayItem::PushClip { .. }));
    assert!(matches!(ops[ops.len() - 1], DisplayItem::PopClip));
}

#[test]
fn scroll_clamps_to_content() {
    let mut tree = UiTree::new();
    let rs = LayoutStyle {
        width: aqua_ui::style::Extent::Length(Length::Px(100.0)),
        height: aqua_ui::style::Extent::Length(Length::Px(100.0)),
        ..Default::default()
    };
    let root = tree.insert(
        None,
        NodeKind::Scroll(ScrollContent {
            offset: Point::ZERO,
        }),
        rs,
    );
    let cs = LayoutStyle {
        width: aqua_ui::style::Extent::Length(Length::Px(100.0)),
        height: aqua_ui::style::Extent::Length(Length::Px(400.0)),
        ..Default::default()
    };
    tree.insert(Some(root), NodeKind::Box(BoxContent::default()), cs);
    tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
        .unwrap();
    assert!(tree.scroll_to(root, Point::new(0.0, 10_000.0)));
    let off = match tree.get(root).unwrap().kind {
        NodeKind::Scroll(s) => s.offset,
        _ => unreachable!(),
    };
    assert_eq!(off.y, 300.0);
}

#[test]
fn keyed_reorder_preserves_identity() {
    let mut tree = UiTree::new();
    let root = tree.mount_spec(column(vec![
        spec_box(1, "row one"),
        spec_box(2, "row two"),
        spec_box(3, "row three"),
    ]));
    tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
        .unwrap();
    let before: Vec<NodeId> = tree.get(root).unwrap().children.clone();
    assert_eq!(before.len(), 3);
    // Reverse the rows by key. Nodes must be reused, not rebuilt.
    let after = tree.sync_children(
        root,
        vec![
            spec_box(3, "row three"),
            spec_box(1, "row one"),
            spec_box(2, "row two"),
        ],
    );
    assert_eq!(after, vec![before[2], before[0], before[1]]);
    assert_eq!(tree.len(), 7); // root + 3 rows + 3 texts, nothing leaked
}

#[test]
fn focus_and_caret_survive_keyed_reorder() {
    let mut tree = UiTree::new();
    let root = tree.mount_spec(column(vec![
        NodeSpec::new(
            NodeKind::text(TextContent::editable("first", false)),
            LayoutStyle::default(),
        )
        .keyed("a"),
        NodeSpec::new(
            NodeKind::text(TextContent::editable("second", false)),
            LayoutStyle::default(),
        )
        .keyed("b"),
    ]));
    tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
        .unwrap();
    let ids: Vec<NodeId> = tree.get(root).unwrap().children.clone();
    // Focus the second row and type into it.
    assert!(tree.set_focused(Some(ids[1])));
    tree.set_text(ids[1], "second!");
    // Reorder: focus and content must follow the key, not the position.
    let after = tree.sync_children(
        root,
        vec![
            NodeSpec::new(
                NodeKind::text(TextContent::editable("", false)),
                LayoutStyle::default(),
            )
            .keyed("b"),
            NodeSpec::new(
                NodeKind::text(TextContent::editable("", false)),
                LayoutStyle::default(),
            )
            .keyed("a"),
        ],
    );
    assert_eq!(after, vec![ids[1], ids[0]]);
    assert_eq!(tree.focused(), Some(ids[1]));
    // Content was updated in place to the synced descriptor's text...
    // (sync carries the new props; identity is what survives).
    assert!(tree.get(ids[1]).is_some());
}

#[test]
fn kind_change_replaces_node() {
    let mut tree = UiTree::new();
    let root = tree.mount_spec(column(vec![NodeSpec::new(
        NodeKind::text(TextContent::label("x")),
        LayoutStyle::default(),
    )
    .keyed("k")]));
    let before: Vec<NodeId> = tree.get(root).unwrap().children.clone();
    let after = tree.sync_children(
        root,
        vec![
            NodeSpec::new(NodeKind::Box(BoxContent::default()), LayoutStyle::default()).keyed("k"),
        ],
    );
    assert_ne!(after[0], before[0]);
    assert!(tree.get(before[0]).is_none());
}

#[test]
fn commands_drain_before_layout_in_order() {
    let mut tree = UiTree::new();
    let root = tree.insert(
        None,
        NodeKind::Box(BoxContent::default()),
        LayoutStyle::default(),
    );
    let text = tree.insert(
        Some(root),
        NodeKind::text(TextContent::label("a")),
        LayoutStyle::default(),
    );
    tree.push_command(UiCommand::SetText {
        node: text,
        text: "hello".into(),
    });
    tree.push_command(UiCommand::SetText {
        node: text,
        text: "hello world".into(),
    });
    assert_eq!(tree.pending_commands(), 2);
    tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
        .unwrap();
    assert_eq!(tree.pending_commands(), 0);
    assert_eq!(tree.get(text).map(text_of).as_deref(), Some("hello world"));
}

#[test]
fn canvas_painter_splices_ops() {
    let mut tree = UiTree::new();
    let root = tree.insert(
        None,
        NodeKind::Box(BoxContent::default()),
        LayoutStyle::default(),
    );
    let canvas = tree.insert(
        Some(root),
        NodeKind::Canvas(CanvasContent { painter: None }),
        LayoutStyle::default(),
    );
    tree.set_canvas_painter(
        canvas,
        Box::new(|bounds| {
            vec![DisplayItem::BackdropBlur {
                bounds,
                radius: 8.0,
            }]
        }),
    );
    tree.compute_layout(Size::new(100.0, 100.0), &NaiveMeasurer)
        .unwrap();
    let ops = tree.emit_scene();
    assert!(ops
        .iter()
        .any(|(_, op)| matches!(op, DisplayItem::BackdropBlur { .. })));
}

#[test]
fn action_callbacks_fire_without_tree_access() {
    use std::sync::{Arc, Mutex};
    let mut tree = UiTree::new();
    let root = tree.insert(
        None,
        NodeKind::Box(BoxContent::default()),
        LayoutStyle::default(),
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen2 = seen.clone();
    tree.set_action_callback(
        root,
        ActionKind::Activate,
        Box::new(move |e| {
            seen2.lock().unwrap().push(e.node);
        }),
    );
    tree.fire_action(ActionEvent {
        source: None,
        node: root,
        kind: ActionKind::Activate,
        text: None,
        focused: None,
        request: None,
    });
    assert_eq!(*seen.lock().unwrap(), vec![root]);
}

fn text_of(r: &NodeRecord) -> String {
    match &r.kind {
        NodeKind::Text(t) => t.text().to_string(),
        _ => String::new(),
    }
}

fn wide_tree(n: usize) -> (UiTree, NodeId, Vec<NodeId>) {
    let mut tree = UiTree::new();
    let root = tree.mount_spec(column((0..n).map(|i| spec_box(i as u64, "leaf")).collect()));
    tree.compute_layout(Size::new(2000.0, 2000.0), &NaiveMeasurer)
        .unwrap();
    let kids = tree.get(root).unwrap().children.clone();
    (tree, root, kids)
}

#[test]
fn insert_spec_into_empty_and_nonempty_parents() {
    let mut tree = UiTree::new();
    // Empty parent: root with no children.
    let root = tree.mount_spec(column(vec![]));
    tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
        .unwrap();
    // Insert a keyed Canvas at index 0 of the empty parent: the fresh
    // detached node must never hit a taffy remove without a parent.
    let canvas = tree
        .insert_spec(
            root,
            0,
            NodeSpec::new(
                NodeKind::Canvas(CanvasContent { painter: None }),
                LayoutStyle::default(),
            )
            .keyed("c"),
        )
        .unwrap();
    // Index past the end clamps; keyed Text lands last.
    let text = tree
        .insert_spec(
            root,
            99,
            NodeSpec::new(
                NodeKind::text(TextContent::label("hi")),
                LayoutStyle::default(),
            )
            .keyed("t"),
        )
        .unwrap();
    // Insert at index 0 pushes the others back.
    let first = tree
        .insert_spec(
            root,
            0,
            NodeSpec::new(NodeKind::Box(BoxContent::default()), LayoutStyle::default()).keyed("b"),
        )
        .unwrap();
    let kids = tree.get(root).unwrap().children.clone();
    assert_eq!(kids, vec![first, canvas, text]);
    // Layout runs cleanly; rects commit for every inserted node.
    tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
        .unwrap();
    assert!(tree.rect(first).is_some());
    assert!(tree.rect(canvas).is_some());
    assert!(tree.rect(text).is_some());
    assert_eq!(tree.len(), 4);
}

#[test]
fn paint_only_change_skips_layout_at_scale() {
    for n in [10usize, 1000, 10000] {
        let (mut tree, _root, kids) = wide_tree(n);
        assert!(!tree.last_stats().layout_skipped);
        let rect_before = tree.rect(kids[n / 2]).unwrap();
        let v0 = tree.content_version();
        // Paint-only mutation: fill color through a paint path.
        {
            let rec = tree.get_mut(kids[0]).unwrap();
            if let NodeKind::Box(ref mut b) = rec.kind {
                let mut paint = b.paint().clone();
                paint.fill = Some(Oklch::from_hex("#123456").unwrap());
                b.set_paint(paint);
            }
        }
        assert!(tree.content_version() > v0);
        tree.compute_layout(Size::new(2000.0, 2000.0), &NaiveMeasurer)
            .unwrap();
        let stats = tree.last_stats();
        assert!(stats.layout_skipped, "n={n}");
        assert_eq!(stats.nodes_measured, 0, "n={n}");
        assert_eq!(stats.nodes_traversed, 0, "n={n}");
        // Committed rects are untouched by the skipped layout.
        assert_eq!(tree.rect(kids[n / 2]).unwrap(), rect_before);
        // ...but the paint delta lists exactly the touched node.
        let changed = tree.changed_paint(v0);
        assert_eq!(changed, vec![kids[0]]);
    }
}

#[test]
fn viewport_change_forces_layout() {
    let (mut tree, _root, _kids) = wide_tree(100);
    tree.compute_layout(Size::new(2000.0, 2000.0), &NaiveMeasurer)
        .unwrap();
    assert!(tree.last_stats().layout_skipped);
    tree.compute_layout(Size::new(800.0, 600.0), &NaiveMeasurer)
        .unwrap();
    assert!(!tree.last_stats().layout_skipped);
}

#[test]
fn emit_semantics_carries_roles_bounds_focus() {
    use aqua_core::{Role, SemanticNode};
    let mut tree = UiTree::new();
    let root = tree.mount_spec(column(vec![
        NodeSpec::new(
            NodeKind::text(TextContent::label("hello")),
            LayoutStyle::default(),
        )
        .keyed("t"),
        NodeSpec::new(NodeKind::Box(BoxContent::default()), LayoutStyle::default()).keyed("b"),
    ]));
    tree.compute_layout(Size::new(300.0, 300.0), &NaiveMeasurer)
        .unwrap();
    let kids = tree.get(root).unwrap().children.clone();
    assert!(tree.set_focusable(kids[1], true));
    tree.set_semantics(
        kids[1],
        NodeSemantics {
            role: Role::Button,
            label: "Add".to_string(),
            disabled: false,
            selected: false,
            value_text: None,
            collection: None,
            ..Default::default()
        },
    );
    assert!(tree.set_focused(Some(kids[1])));
    let nodes: Vec<SemanticNode> = tree.emit_semantics();
    assert_eq!(nodes.len(), 3);
    let button = nodes.iter().find(|n| n.node == kids[1]).unwrap();
    assert_eq!(button.role, Role::Button);
    assert_eq!(button.label, "Add");
    assert!(button.focused);
    assert!(button.bounds.is_some());
    assert_eq!(button.children.len(), 0);
    // Text label falls back to content; root lists both children.
    let text = nodes.iter().find(|n| n.node == kids[0]).unwrap();
    assert_eq!(text.label, "hello");
    let root_node = nodes.iter().find(|n| n.node == root).unwrap();
    assert_eq!(root_node.children, kids);
    assert!(!root_node.focused);
}

#[test]
fn unknown_semantics_update_fails_closed() {
    use aqua_core::CollectionSemantics;
    let mut tree = UiTree::new();
    let bogus = NodeId::from_raw(RawId::INVALID);
    assert!(!tree.set_semantics(
        bogus,
        NodeSemantics {
            role: Role::Button,
            label: String::new(),
            disabled: false,
            selected: false,
            value_text: None,
            collection: Some(Box::new(CollectionSemantics {
                set_size: Some(100),
                position_in_set: Some(1),
                ..Default::default()
            })),
            ..Default::default()
        }
    ));
}

#[test]
fn collection_semantics_round_trip_through_emit() {
    use aqua_core::CollectionSemantics;
    let mut tree = UiTree::new();
    let root = tree.mount_spec(column(vec![spec_box(1, "row one")]));
    let row = tree.get(root).unwrap().children[0];
    assert!(tree.set_semantics(
        row,
        NodeSemantics {
            role: Role::ListItem,
            label: String::new(),
            disabled: false,
            selected: false,
            value_text: None,
            collection: Some(Box::new(CollectionSemantics {
                set_size: Some(100),
                position_in_set: Some(42),
                ..Default::default()
            })),
            ..Default::default()
        }
    ));
    // Default is None (non-collection nodes report no coordinates).
    assert!(tree.get(root).unwrap().semantics.collection.is_none());
    let nodes = tree.emit_semantics();
    let sem = nodes.iter().find(|n| n.node == row).unwrap();
    assert_eq!(sem.role, Role::ListItem);
    assert_eq!(
        sem.collection,
        Some(CollectionSemantics {
            set_size: Some(100),
            position_in_set: Some(42),
            ..Default::default()
        })
    );
    let root_sem = nodes.iter().find(|n| n.node == root).unwrap();
    assert_eq!(root_sem.collection, None);
}

#[test]
fn managed_container_skips_children_and_scroll() {
    use aqua_ui::style::Length;
    // Driver-owned containers: style/paint flow, children and scroll
    // stay with the driver even when the fresh spec disagrees.
    let mut tree = UiTree::new();
    let root = tree.mount_spec(column(vec![]));
    let body = tree
        .insert_spec(
            root,
            0,
            NodeSpec::new(
                NodeKind::Scroll(ScrollContent {
                    offset: Point::new(0.0, 120.0),
                }),
                LayoutStyle {
                    width: aqua_ui::style::Extent::Length(Length::Px(200.0)),
                    height: aqua_ui::style::Extent::Length(Length::Px(200.0)),
                    ..Default::default()
                },
            )
            .keyed("body"),
        )
        .unwrap();
    let row = tree
        .insert_spec(
            body,
            0,
            NodeSpec::new(
                NodeKind::text(TextContent::label("row")),
                LayoutStyle::default(),
            )
            .keyed("row-7"),
        )
        .unwrap();
    // Fresh managed spec: zero offset, no children, different paint.
    let mut fresh = NodeSpec::new(
        NodeKind::Scroll(ScrollContent {
            offset: Point::ZERO,
        }),
        LayoutStyle {
            width: aqua_ui::style::Extent::Length(Length::Px(200.0)),
            height: aqua_ui::style::Extent::Length(Length::Px(200.0)),
            ..Default::default()
        },
    );
    fresh.key = Some(hash_key("body"));
    fresh.paint = Paint {
        fill: Some(Oklch::BLACK),
        ..Default::default()
    };
    fresh.collection_managed = true;
    let ids = tree.sync_children(root, vec![fresh]);
    assert_eq!(ids, vec![body]);
    // Scroll offset preserved (not clobbered to zero).
    assert_eq!(tree.scroll_offset(body), Some(Point::new(0.0, 120.0)));
    // Realized children preserved (not replaced by the empty shell).
    assert_eq!(tree.get(body).unwrap().children, vec![row]);
    // Paint still flowed through.
    assert_eq!(tree.paint(body).unwrap().fill, Some(Oklch::BLACK));
}

#[test]
fn large_keyed_reorder_preserves_identity() {
    // O(n) reconciliation (index map + draining iterator): reversing
    // 2000 keyed rows reuses every node instead of rebuilding.
    let n = 2000usize;
    let make = |rev: bool| {
        let mut idx: Vec<usize> = (0..n).collect();
        if rev {
            idx.reverse();
        }
        column(
            idx.into_iter()
                .map(|i| spec_box(i as u64, "leaf"))
                .collect(),
        )
    };
    let mut tree = UiTree::new();
    let root = tree.mount_spec(make(false));
    let before: Vec<NodeId> = tree.get(root).unwrap().children.clone();
    let after = tree.sync_children(root, make(true).children);
    assert_eq!(after.len(), n);
    for (i, id) in after.iter().enumerate() {
        assert_eq!(*id, before[n - 1 - i]);
    }
    assert_eq!(tree.len(), 2 * n + 1);
}
#[test]
fn removing_row_with_focused_descendant_restores_live_parent() {
    let mut tree = UiTree::new();
    let root = tree.insert(
        None,
        NodeKind::Box(BoxContent::default()),
        LayoutStyle::default(),
    );
    let row = tree.insert(
        Some(root),
        NodeKind::Box(BoxContent::default()),
        LayoutStyle::default(),
    );
    let field = tree.insert(
        Some(row),
        NodeKind::text(TextContent::editable("draft", false)),
        LayoutStyle::default(),
    );
    tree.set_focusable(field, true);
    assert!(tree.set_focused(Some(field)));
    assert!(tree.remove(row));
    assert_eq!(tree.focused(), Some(root));
    assert!(tree.get(field).is_none());
}
#[test]
fn synchronized_fresh_children_keep_parent_chain() {
    let mut tree = UiTree::new();
    let root = tree.insert(
        None,
        NodeKind::Box(BoxContent::default()),
        LayoutStyle::default(),
    );
    let child = NodeSpec::new(NodeKind::Box(BoxContent::default()), LayoutStyle::default()).child(
        NodeSpec::new(
            NodeKind::text(TextContent::label("nested")),
            LayoutStyle::default(),
        ),
    );
    let ids = tree.sync_children(root, vec![child]);
    assert_eq!(tree.get(ids[0]).unwrap().parent, Some(root));
    let grandchild = tree.get(ids[0]).unwrap().children[0];
    assert_eq!(tree.get(grandchild).unwrap().parent, Some(ids[0]));
}

#[test]
fn text_scale_doubles_effective_style_and_reflows_without_clipping_at_320px() {
    let mut tc = TextContent::label("Resize text test");
    tc.font_size = 16.0;
    let base = tc.effective_text_style_scaled(1.0);
    let doubled = tc.effective_text_style_scaled(2.0);
    assert_eq!(doubled.size_px, base.size_px * 2.0);
    assert!((doubled.line_height_px - base.line_height_px * 2.0).abs() < 1e-4);

    let mut tree = UiTree::new();
    let root = tree.insert(
        None,
        NodeKind::Box(BoxContent::default()),
        LayoutStyle {
            width: aqua_ui::style::Extent::Length(Length::Px(320.0)),
            ..Default::default()
        },
    );
    let mut label = TextContent::label(
        "This paragraph should wrap cleanly at 200 percent text scale inside 320px",
    );
    label.font_size = 16.0;
    label.wrap = true;
    let text_id = tree.insert(Some(root), NodeKind::text(label), LayoutStyle::default());

    tree.compute_layout(Size::new(320.0, 600.0), &NaiveMeasurer)
        .expect("100% layout succeeds");
    let r100 = tree.rect(text_id).expect("rect at 100%");

    assert!(tree.set_text_scale(2.0));
    assert!(!tree.set_text_scale(2.0)); // idempotent
    assert_eq!(tree.text_scale(), 2.0);

    tree.compute_layout(Size::new(320.0, 600.0), &NaiveMeasurer)
        .expect("200% layout succeeds");
    let r200 = tree.rect(text_id).expect("rect at 200%");
    assert!(
        r200.w <= 320.0 + 0.5,
        "width stays within 320px: {}",
        r200.w
    );
    assert!(
        r200.h > r100.h,
        "height grows when text doubles: {} -> {}",
        r100.h,
        r200.h
    );
}
