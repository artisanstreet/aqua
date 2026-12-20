use aqua_core::Insets;
use aqua_layout::mapping::{dimension, to_taffy};
use aqua_style::{px, Axis, Extent, LayoutStyle, Length, Style};
use taffy::prelude::TaffyAuto as _;
use taffy::style::{Dimension, Display, FlexDirection};

#[test]
fn flex_row_maps_to_taffy() {
    let style = LayoutStyle {
        axis: Axis::Row,
        gap: 8.0,
        width: Extent::Length(Length::Px(100.0)),
        ..Default::default()
    };
    let mapped = to_taffy(&style);
    assert_eq!(mapped.display, Display::Flex);
    assert_eq!(mapped.flex_direction, FlexDirection::Row);
    assert_eq!(mapped.size.width, Dimension::length(100.0));
}

#[test]
fn grid_tracks_map() {
    let style = LayoutStyle {
        grid_columns: Some(vec![Length::Px(40.0), Length::Auto]),
        ..Default::default()
    };
    let mapped = to_taffy(&style);
    assert_eq!(mapped.display, Display::Grid);
    assert_eq!(mapped.grid.as_ref().unwrap().grid_template_columns.len(), 2);
}

#[test]
fn length_conversions() {
    assert_eq!(dimension(Length::Auto), Dimension::AUTO);
    assert_eq!(dimension(Length::Px(4.0)), Dimension::length(4.0));
    assert_eq!(dimension(Length::Pct(50.0)), Dimension::percent(0.5));
}

#[test]
fn resolved_style_maps_through_taffy() {
    let style = Style::new()
        .width(px(100.0))
        .height(px(50.0))
        .column()
        .gap(8.0)
        .padding_insets(Insets::hv(12.0, 4.0));
    let mapped = to_taffy(&style.resolve_layout());
    assert_eq!(mapped.flex_direction, FlexDirection::Column);
    assert_eq!(mapped.size.width, Dimension::length(100.0));
    assert_eq!(mapped.size.height, Dimension::length(50.0));
}

struct Laid {
    tree: taffy::TaffyTree<f32>,
    root: taffy::NodeId,
    children: Vec<taffy::NodeId>,
}

impl Laid {
    fn new(parent: &LayoutStyle, children: &[LayoutStyle]) -> Self {
        let mut tree: taffy::TaffyTree<f32> = taffy::TaffyTree::new();
        let children: Vec<_> = children
            .iter()
            .map(|style| tree.new_leaf(to_taffy(style)).unwrap())
            .collect();
        let root = tree.new_with_children(to_taffy(parent), &children).unwrap();
        Self {
            tree,
            root,
            children,
        }
    }

    fn with_text(parent: &LayoutStyle, children: &[(LayoutStyle, f32)]) -> Self {
        let mut tree: taffy::TaffyTree<f32> = taffy::TaffyTree::new();
        let children: Vec<_> = children
            .iter()
            .map(|(style, words)| tree.new_leaf_with_context(to_taffy(style), *words).unwrap())
            .collect();
        let root = tree.new_with_children(to_taffy(parent), &children).unwrap();
        Self {
            tree,
            root,
            children,
        }
    }

    fn compute(mut self, width: f32, height: f32) -> Self {
        self.tree
            .compute_layout_with_measure(
                self.root,
                taffy::geometry::Size {
                    width: taffy::style::AvailableSpace::Definite(width),
                    height: taffy::style::AvailableSpace::Definite(height),
                },
                |input, _, words, style| {
                    let count = words.map_or(0.0, |words| *words);
                    taffy::compute_leaf_layout(
                        input,
                        style,
                        |_, _| 0.0,
                        |known, available| {
                            let word: f32 = 10.0;
                            let width = match available.width {
                                taffy::style::AvailableSpace::MinContent => word.min(word * count),
                                taffy::style::AvailableSpace::MaxContent => word * count,
                                taffy::style::AvailableSpace::Definite(w) => {
                                    (word * count).min(w.max(word))
                                }
                            };
                            let lines = if width > 0.0 {
                                (word * count / width).ceil().max(1.0)
                            } else {
                                0.0
                            };
                            taffy::geometry::Size {
                                width: known.width.unwrap_or(width),
                                height: known.height.unwrap_or(lines * 10.0),
                            }
                        },
                    )
                },
            )
            .unwrap();
        self
    }

    fn rect(&self, index: usize) -> (f32, f32, f32, f32) {
        let layout = self.tree.layout(self.children[index]).unwrap();
        (
            layout.location.x,
            layout.location.y,
            layout.size.width,
            layout.size.height,
        )
    }
}

fn block(width: f32, height: f32) -> LayoutStyle {
    LayoutStyle {
        width: Extent::Length(Length::Px(width)),
        height: Extent::Length(Length::Px(height)),
        flex_shrink: 0.0,
        ..Default::default()
    }
}

#[test]
fn order_rearranges_flex_items_without_reordering_children() {
    let ordered = |order: i32| LayoutStyle {
        order,
        ..block(10.0, 10.0)
    };
    let laid = Laid::new(
        &LayoutStyle::default(),
        &[ordered(2), ordered(-1), ordered(0)],
    )
    .compute(100.0, 100.0);
    assert_eq!(laid.rect(0).0, 20.0);
    assert_eq!(laid.rect(1).0, 0.0);
    assert_eq!(laid.rect(2).0, 10.0);
}

#[test]
fn order_rearranges_grid_auto_placement() {
    let grid = LayoutStyle {
        grid_columns: Some(vec![Length::Px(30.0), Length::Px(30.0)]),
        ..Default::default()
    };
    let ordered = |order: i32| LayoutStyle {
        order,
        height: Extent::Length(Length::Px(10.0)),
        ..Default::default()
    };
    let laid = Laid::new(&grid, &[ordered(1), ordered(0), ordered(0)]).compute(100.0, 100.0);
    assert_eq!((laid.rect(1).0, laid.rect(1).1), (0.0, 0.0));
    assert_eq!((laid.rect(2).0, laid.rect(2).1), (30.0, 0.0));
    assert_eq!((laid.rect(0).0, laid.rect(0).1), (0.0, 10.0));
}

fn assert_ordered_items_keep_their_out_of_flow_descendants(container: taffy::Style) {
    use taffy::geometry::{Rect, Size};
    use taffy::prelude::TaffyMaxContent as _;
    use taffy::style::{LengthPercentageAuto, Position};
    let mut tree: taffy::TaffyTree<()> = taffy::TaffyTree::new();
    let fixed = |order: i32| taffy::Style {
        position: Position::Static,
        size: Size {
            width: Dimension::length(10.0),
            height: Dimension::length(10.0),
        },
        flex_shrink: 0.0,
        order,
        ..Default::default()
    };
    let mut pin = |left: f32| {
        tree.new_leaf(taffy::Style {
            position: Position::Absolute,
            inset: Rect {
                left: LengthPercentageAuto::length(left),
                top: LengthPercentageAuto::length(3.0),
                right: LengthPercentageAuto::AUTO,
                bottom: LengthPercentageAuto::AUTO,
            },
            size: Size {
                width: Dimension::length(4.0),
                height: Dimension::length(4.0),
            },
            ..Default::default()
        })
        .unwrap()
    };
    let late_pin = pin(7.0);
    let early_pin = pin(50.0);
    let late = tree.new_with_children(fixed(1), &[late_pin]).unwrap();
    let early = tree.new_with_children(fixed(0), &[early_pin]).unwrap();
    let root = tree
        .new_with_children(
            taffy::Style {
                position: Position::Relative,
                size: Size {
                    width: Dimension::length(100.0),
                    height: Dimension::length(100.0),
                },
                ..container
            },
            &[late, early],
        )
        .unwrap();
    tree.compute_layout(root, Size::MAX_CONTENT).unwrap();
    assert_eq!(tree.layout(late).unwrap().location.x, 10.0);
    assert_eq!(tree.layout(early).unwrap().location.x, 0.0);
    let placed = |node| {
        let layout = tree.layout(node).unwrap();
        (layout.size.width, layout.location.x, layout.location.y)
    };
    assert_eq!(placed(late_pin), (4.0, 7.0, 3.0));
    assert_eq!(placed(early_pin), (4.0, 50.0, 3.0));
}

#[test]
fn ordered_flex_items_keep_their_out_of_flow_descendants() {
    assert_ordered_items_keep_their_out_of_flow_descendants(taffy::Style::default());
}

#[test]
fn ordered_grid_items_keep_their_out_of_flow_descendants() {
    let grid = to_taffy(&LayoutStyle {
        grid_columns: Some(vec![Length::Px(10.0), Length::Px(10.0)]),
        ..Default::default()
    });
    assert_ordered_items_keep_their_out_of_flow_descendants(grid);
}

#[test]
fn aspect_ratio_derives_the_missing_dimension() {
    let laid = Laid::new(
        &LayoutStyle {
            align: taffy::style::AlignItems::START,
            ..Default::default()
        },
        &[LayoutStyle {
            width: Extent::Length(Length::Px(120.0)),
            aspect_ratio: Some(3.0),
            ..Default::default()
        }],
    )
    .compute(400.0, 400.0);
    assert_eq!(laid.rect(0).3, 40.0);
}

#[test]
fn flex_basis_sets_the_starting_size_before_free_space_is_shared() {
    let item = |basis: f32| LayoutStyle {
        flex_basis: Length::Px(basis),
        flex_grow: 1.0,
        height: Extent::Length(Length::Px(10.0)),
        ..Default::default()
    };
    let laid = Laid::new(
        &LayoutStyle {
            width: Extent::Length(Length::Px(100.0)),
            ..Default::default()
        },
        &[item(40.0), item(0.0)],
    )
    .compute(100.0, 100.0);
    assert_eq!(laid.rect(0).2, 70.0);
    assert_eq!(laid.rect(1).2, 30.0);
}

#[test]
fn align_content_distributes_wrapped_lines() {
    let wrapping = |align_content| LayoutStyle {
        width: Extent::Length(Length::Px(100.0)),
        height: Extent::Length(Length::Px(100.0)),
        wrap: true,
        align_content,
        ..Default::default()
    };
    let items = [block(60.0, 10.0), block(60.0, 10.0)];
    let start =
        Laid::new(&wrapping(taffy::style::AlignContent::START), &items).compute(100.0, 100.0);
    assert_eq!(start.rect(1).1, 10.0);
    let center =
        Laid::new(&wrapping(taffy::style::AlignContent::CENTER), &items).compute(100.0, 100.0);
    assert_eq!(center.rect(0).1, 40.0);
    assert_eq!(center.rect(1).1, 50.0);
    let between = Laid::new(&wrapping(taffy::style::AlignContent::SPACE_BETWEEN), &items)
        .compute(100.0, 100.0);
    assert_eq!(between.rect(1).1, 90.0);
}

#[test]
fn content_size_keywords_size_items_from_their_content() {
    let column = LayoutStyle {
        axis: Axis::Column,
        width: Extent::Length(Length::Px(100.0)),
        ..Default::default()
    };
    let text = |width: Extent| LayoutStyle {
        width,
        ..Default::default()
    };
    let laid = Laid::with_text(
        &column,
        &[
            (text(Extent::AUTO), 4.0),
            (text(Extent::MinContent), 4.0),
            (text(Extent::MaxContent), 4.0),
            (text(Extent::FitContent), 4.0),
            (text(Extent::FitContent), 20.0),
        ],
    )
    .compute(100.0, 400.0);
    assert_eq!(laid.rect(0).2, 100.0);
    assert_eq!((laid.rect(1).2, laid.rect(1).3), (10.0, 40.0));
    assert_eq!((laid.rect(2).2, laid.rect(2).3), (40.0, 10.0));
    assert_eq!(laid.rect(3).2, 40.0);
    assert_eq!(laid.rect(4).2, 100.0);
    assert_eq!(laid.rect(4).3, 20.0);
}

#[test]
fn content_width_keywords_are_clamped_before_the_height_is_measured() {
    let laid = Laid::with_text(
        &LayoutStyle {
            axis: Axis::Column,
            width: Extent::Length(Length::Px(100.0)),
            ..Default::default()
        },
        &[(
            LayoutStyle {
                width: Extent::MaxContent,
                max_width: Length::Px(20.0),
                ..Default::default()
            },
            4.0,
        )],
    )
    .compute(100.0, 400.0);
    assert_eq!((laid.rect(0).2, laid.rect(0).3), (20.0, 20.0));
}

#[test]
fn content_width_keywords_size_grid_rows_from_the_wrapped_text() {
    let laid = Laid::with_text(
        &LayoutStyle {
            width: Extent::Length(Length::Px(100.0)),
            grid_columns: Some(vec![Length::Px(100.0)]),
            ..Default::default()
        },
        &[
            (
                LayoutStyle {
                    width: Extent::MinContent,
                    ..Default::default()
                },
                4.0,
            ),
            (LayoutStyle::default(), 1.0),
        ],
    )
    .compute(100.0, 400.0);
    assert_eq!((laid.rect(0).2, laid.rect(0).3), (10.0, 40.0));
    assert_eq!(laid.rect(1).1, 40.0);
}
