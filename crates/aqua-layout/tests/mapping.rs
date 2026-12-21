use aqua_core::Insets;
use aqua_layout::mapping::{dimension, to_taffy};
use core::num::{NonZeroI16, NonZeroU16};

use aqua_style::{
    auto_fill, fr, minmax, px, repeat, AutoRepeat, AutoTemplate, Axis, Extent, FixedTrack,
    GridLine, GridPlacement, GridTemplate, GridTrack, LayoutStyle, Length, MaxTrack, MinTrack,
    NonEmpty, Spacing, Style, Track,
};
use taffy::prelude::TaffyAuto as _;
use taffy::style::{Dimension, Display, FlexDirection};

#[test]
fn flex_row_maps_to_taffy() {
    let style = LayoutStyle {
        axis: Axis::Row,
        gap: Spacing::Px(8.0),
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
        grid_columns: Some(vec![Length::Px(40.0), Length::Auto].into()),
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
        grid_columns: Some(vec![Length::Px(30.0), Length::Px(30.0)].into()),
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
        grid_columns: Some(vec![Length::Px(10.0), Length::Px(10.0)].into()),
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
            grid_columns: Some(vec![Length::Px(100.0)].into()),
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

const ONE: NonZeroU16 = NonZeroU16::new(1).unwrap();
const TWO: NonZeroU16 = NonZeroU16::new(2).unwrap();
const THREE: NonZeroU16 = NonZeroU16::new(3).unwrap();

fn line(index: i16) -> NonZeroI16 {
    NonZeroI16::new(index).expect("test grid lines are non-zero")
}

fn cell() -> LayoutStyle {
    LayoutStyle {
        height: Extent::Length(Length::Px(10.0)),
        ..Default::default()
    }
}

fn wide(width: f32) -> Extent {
    Extent::Length(Length::Px(width))
}

#[test]
fn fr_tracks_share_the_space_left_after_fixed_tracks() {
    let grid = LayoutStyle {
        width: wide(400.0),
        grid_columns: Some(GridTemplate::explicit([
            GridTrack::from(Track::px(100.0)),
            fr(1.0).into(),
            fr(2.0).into(),
        ])),
        ..Default::default()
    };
    let laid = Laid::new(&grid, &[cell(), cell(), cell()]).compute(400.0, 100.0);
    assert_eq!((laid.rect(0).0, laid.rect(0).2), (0.0, 100.0));
    assert_eq!((laid.rect(1).0, laid.rect(1).2), (100.0, 100.0));
    assert_eq!((laid.rect(2).0, laid.rect(2).2), (200.0, 200.0));
}

#[test]
fn minmax_tracks_grow_to_their_maximum_and_never_shrink_below_their_minimum() {
    let grid = |width: f32| LayoutStyle {
        width: wide(width),
        grid_columns: Some(GridTemplate::explicit([repeat(
            TWO,
            [minmax(MinTrack::Px(50.0), MaxTrack::Px(120.0))],
        )])),
        ..Default::default()
    };
    let roomy = Laid::new(&grid(400.0), &[cell(), cell()]).compute(400.0, 100.0);
    assert_eq!((roomy.rect(0).2, roomy.rect(1).0), (120.0, 120.0));
    let tight = Laid::new(&grid(80.0), &[cell(), cell()]).compute(80.0, 100.0);
    assert_eq!((tight.rect(0).2, tight.rect(1).0), (50.0, 50.0));
}

#[test]
fn auto_fill_repeats_as_many_tracks_as_fit() {
    let grid = LayoutStyle {
        width: wide(250.0),
        grid_columns: Some(auto_fill([FixedTrack::px(80.0)])),
        ..Default::default()
    };
    let laid = Laid::new(&grid, &[cell(), cell(), cell(), cell()]).compute(250.0, 100.0);
    assert_eq!((laid.rect(0).0, laid.rect(0).1), (0.0, 0.0));
    assert_eq!((laid.rect(2).0, laid.rect(2).1), (160.0, 0.0));
    assert_eq!((laid.rect(3).0, laid.rect(3).1), (0.0, 10.0));
}

#[test]
fn auto_repeat_keeps_the_fixed_tracks_around_it() {
    let grid = LayoutStyle {
        width: wide(300.0),
        grid_columns: Some(GridTemplate::Auto(AutoTemplate {
            before: vec![FixedTrack::px(40.0)],
            repeat: AutoRepeat::Fill,
            tracks: NonEmpty::new(
                FixedTrack::AtLeast(aqua_style::Limit::Px(70.0), MaxTrack::Fr(1.0)),
                Vec::new(),
            ),
            after: vec![FixedTrack::px(20.0)],
        })),
        ..Default::default()
    };
    let laid = Laid::new(&grid, &[cell(), cell(), cell(), cell(), cell()]).compute(300.0, 100.0);
    assert_eq!(laid.rect(0).2, 40.0);
    assert_eq!((laid.rect(1).0, laid.rect(1).2), (40.0, 80.0));
    assert_eq!((laid.rect(3).0, laid.rect(3).2), (200.0, 80.0));
    assert_eq!((laid.rect(4).0, laid.rect(4).2), (280.0, 20.0));
}

#[test]
fn counted_repeat_expands_its_track_list() {
    let grid = LayoutStyle {
        width: wide(300.0),
        grid_columns: Some(GridTemplate::explicit([repeat(
            TWO,
            [Track::px(20.0), fr(1.0)],
        )])),
        ..Default::default()
    };
    let laid = Laid::new(&grid, &[cell(), cell(), cell(), cell()]).compute(300.0, 100.0);
    assert_eq!(laid.rect(1).2, 130.0);
    assert_eq!(laid.rect(2).0, 150.0);
    assert_eq!(laid.rect(3).0, 170.0);
}

#[test]
fn children_place_themselves_on_lines_and_span_tracks() {
    let grid = LayoutStyle {
        width: wide(300.0),
        grid_columns: Some(GridTemplate::explicit([repeat(THREE, [fr(1.0)])])),
        grid_auto_rows: vec![Track::px(20.0)],
        ..Default::default()
    };
    let spanning = LayoutStyle {
        grid_column: GridPlacement::span(TWO),
        ..Default::default()
    };
    let placed = LayoutStyle {
        grid_column: GridPlacement::lines(line(1), line(2)),
        grid_row: GridPlacement::from_line(line(2), TWO),
        ..Default::default()
    };
    let tail = LayoutStyle {
        grid_column: GridPlacement {
            start: GridLine::Line(line(-2)),
            end: GridLine::Span(ONE),
        },
        ..Default::default()
    };
    let laid = Laid::new(&grid, &[spanning, placed, tail]).compute(300.0, 200.0);
    assert_eq!(laid.rect(0), (0.0, 0.0, 200.0, 20.0));
    assert_eq!(laid.rect(1), (0.0, 20.0, 100.0, 40.0));
    assert_eq!(laid.rect(2), (200.0, 0.0, 100.0, 20.0));
}

#[test]
fn percentage_padding_resolves_against_the_containing_block_width() {
    let parent = LayoutStyle {
        width: Extent::Length(Length::Px(400.0)),
        height: Extent::Length(Length::Px(300.0)),
        align: taffy::style::AlignItems::START,
        ..Default::default()
    };
    let padded = LayoutStyle {
        width: Extent::Length(Length::Px(100.0)),
        height: Extent::Length(Length::Px(50.0)),
        padding: aqua_style::Edges::uniform(Spacing::Pct(10.0)),
        ..Default::default()
    };
    let inner = LayoutStyle {
        flex_grow: 1.0,
        ..Default::default()
    };
    let mut tree: taffy::TaffyTree<f32> = taffy::TaffyTree::new();
    let leaf = tree.new_leaf(to_taffy(&inner)).unwrap();
    let middle = tree.new_with_children(to_taffy(&padded), &[leaf]).unwrap();
    let root = tree
        .new_with_children(to_taffy(&parent), &[middle])
        .unwrap();
    tree.compute_layout(
        root,
        taffy::geometry::Size {
            width: taffy::style::AvailableSpace::Definite(400.0),
            height: taffy::style::AvailableSpace::Definite(300.0),
        },
    )
    .unwrap();
    let laid = tree.layout(middle).unwrap();
    assert_eq!(laid.padding.left, 40.0);
    assert_eq!(laid.padding.top, 40.0);
    assert_eq!(tree.layout(leaf).unwrap().location.x, 40.0);
}

#[test]
fn auto_margins_absorb_free_space_on_their_side() {
    let row = LayoutStyle {
        width: Extent::Length(Length::Px(200.0)),
        height: Extent::Length(Length::Px(100.0)),
        ..Default::default()
    };
    let centered = LayoutStyle {
        margin: aqua_style::Edges::<aqua_style::Offset>::AUTO,
        ..block(40.0, 20.0)
    };
    let pushed = LayoutStyle {
        margin: aqua_style::Edges {
            left: aqua_style::Offset::Auto,
            ..aqua_style::Edges::<aqua_style::Offset>::ZERO
        },
        ..block(20.0, 20.0)
    };
    let laid = Laid::new(&row, &[centered.clone()]).compute(200.0, 100.0);
    assert_eq!((laid.rect(0).0, laid.rect(0).1), (80.0, 40.0));
    let laid = Laid::new(&row, &[block(20.0, 20.0), pushed]).compute(200.0, 100.0);
    assert_eq!(laid.rect(1).0, 180.0);
}

#[test]
fn percentage_margins_and_gaps_resolve_against_the_container() {
    let row = LayoutStyle {
        width: Extent::Length(Length::Px(200.0)),
        height: Extent::Length(Length::Px(100.0)),
        gap: Spacing::Pct(10.0),
        ..Default::default()
    };
    let shifted = LayoutStyle {
        margin: aqua_style::Edges {
            left: aqua_style::Offset::Pct(25.0),
            ..aqua_style::Edges::<aqua_style::Offset>::ZERO
        },
        ..block(10.0, 10.0)
    };
    let laid = Laid::new(&row, &[shifted, block(10.0, 10.0)]).compute(200.0, 100.0);
    assert_eq!(laid.rect(0).0, 50.0);
    assert_eq!(laid.rect(1).0, 80.0);
}

#[test]
fn auto_gap_is_the_normal_zero_gap() {
    let style = Style::new()
        .gap_spacing(Length::Auto.into())
        .resolve_layout();
    let laid = Laid::new(
        &LayoutStyle {
            width: Extent::Length(Length::Px(100.0)),
            ..style
        },
        &[block(10.0, 10.0), block(10.0, 10.0)],
    )
    .compute(100.0, 100.0);
    assert_eq!(laid.rect(1).0, 10.0);
}

#[test]
fn absolute_insets_accept_percentages_and_auto() {
    let parent = LayoutStyle {
        width: Extent::Length(Length::Px(200.0)),
        height: Extent::Length(Length::Px(100.0)),
        ..Default::default()
    };
    let pinned = LayoutStyle {
        absolute: Some(aqua_style::Absolute {
            left: aqua_style::Offset::Pct(50.0),
            top: aqua_style::Offset::Auto,
            right: aqua_style::Offset::Auto,
            bottom: aqua_style::Offset::Pct(10.0),
        }),
        ..block(20.0, 20.0)
    };
    let stretched = LayoutStyle {
        absolute: Some(aqua_style::Absolute {
            left: aqua_style::Offset::Pct(25.0),
            right: aqua_style::Offset::Pct(25.0),
            top: aqua_style::Offset::Px(0.0),
            bottom: aqua_style::Offset::Auto,
        }),
        height: Extent::Length(Length::Px(10.0)),
        ..Default::default()
    };
    let laid = Laid::new(&parent, &[pinned, stretched]).compute(200.0, 100.0);
    assert_eq!((laid.rect(0).0, laid.rect(0).1), (100.0, 70.0));
    assert_eq!((laid.rect(1).0, laid.rect(1).2), (50.0, 100.0));
}
