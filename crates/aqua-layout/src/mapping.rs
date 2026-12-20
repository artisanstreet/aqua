use aqua_core::Insets;
use aqua_style::{
    AutoRepeat, Axis, Extent, GridFlow, GridLine, GridPlacement, GridTemplate, GridTrack,
    LayoutStyle, Length, Limit, MaxTrack, MinTrack, Track,
};
use taffy::prelude::TaffyAuto as _;
use taffy::style::{
    Dimension, Display, FlexDirection, FlexWrap, GridAutoFlow, GridTemplateComponent,
    GridTemplateRepetition, LengthPercentage, LengthPercentageAuto, MaxTrackSizingFunction,
    MinTrackSizingFunction, Position, RepetitionCount, TrackSizingFunction,
};

fn length(value: f32) -> LengthPercentage {
    LengthPercentage::length(value)
}

pub fn dimension(value: Length) -> Dimension {
    match value {
        Length::Px(v) => Dimension::length(v),
        Length::Pct(p) => Dimension::percent(p / 100.0),
        Length::Auto => Dimension::AUTO,
    }
}

pub fn extent(value: Extent) -> Dimension {
    match value {
        Extent::Length(length) => dimension(length),
        Extent::MinContent => Dimension::min_content(),
        Extent::MaxContent => Dimension::max_content(),
        Extent::FitContent => Dimension::fit_content(),
    }
}

fn bound(value: Length) -> LengthPercentageAuto {
    match value {
        Length::Px(v) => LengthPercentageAuto::length(v),
        Length::Pct(p) => LengthPercentageAuto::percent(p / 100.0),
        Length::Auto => LengthPercentageAuto::AUTO,
    }
}

#[must_use]
pub fn track(value: Track) -> TrackSizingFunction {
    let min = match value.min {
        MinTrack::Px(v) => MinTrackSizingFunction::length(v),
        MinTrack::Pct(p) => MinTrackSizingFunction::percent(p / 100.0),
        MinTrack::Auto => MinTrackSizingFunction::AUTO,
        MinTrack::MinContent => MinTrackSizingFunction::min_content(),
        MinTrack::MaxContent => MinTrackSizingFunction::max_content(),
    };
    let max = match value.max {
        MaxTrack::Px(v) => MaxTrackSizingFunction::length(v),
        MaxTrack::Pct(p) => MaxTrackSizingFunction::percent(p / 100.0),
        MaxTrack::Fr(f) => MaxTrackSizingFunction::fr(f),
        MaxTrack::Auto => MaxTrackSizingFunction::AUTO,
        MaxTrack::MinContent => MaxTrackSizingFunction::min_content(),
        MaxTrack::MaxContent => MaxTrackSizingFunction::max_content(),
        MaxTrack::FitContent(Limit::Px(v)) => MaxTrackSizingFunction::fit_content_px(v),
        MaxTrack::FitContent(Limit::Pct(p)) => {
            MaxTrackSizingFunction::fit_content_percent(p / 100.0)
        }
    };
    TrackSizingFunction { min, max }
}

fn repetition(
    count: RepetitionCount,
    tracks: impl Iterator<Item = Track>,
) -> GridTemplateComponent<String> {
    GridTemplateComponent::Repeat(GridTemplateRepetition {
        count,
        tracks: tracks.map(track).collect(),
        line_names: Vec::new(),
    })
}

fn grid_track(value: &GridTrack) -> GridTemplateComponent<String> {
    match value {
        GridTrack::Single(single) => GridTemplateComponent::Single(track(*single)),
        GridTrack::Repeat(count, tracks) => {
            repetition(RepetitionCount::Count(count.get()), tracks.iter().copied())
        }
    }
}

fn template(value: &GridTemplate) -> Vec<GridTemplateComponent<String>> {
    match value {
        GridTemplate::Explicit(tracks) => tracks.iter().map(grid_track).collect(),
        GridTemplate::Auto(auto) => {
            let single = |fixed: &aqua_style::FixedTrack| {
                GridTemplateComponent::Single(track(fixed.track()))
            };
            let count = match auto.repeat {
                AutoRepeat::Fill => RepetitionCount::AutoFill,
                AutoRepeat::Fit => RepetitionCount::AutoFit,
            };
            auto.before
                .iter()
                .map(single)
                .chain(core::iter::once(repetition(
                    count,
                    auto.tracks.iter().map(|fixed| fixed.track()),
                )))
                .chain(auto.after.iter().map(single))
                .collect()
        }
    }
}

fn grid_line(value: GridLine) -> taffy::style::GridPlacement<String> {
    match value {
        GridLine::Auto => taffy::style::GridPlacement::Auto,
        GridLine::Line(index) => taffy::style::GridPlacement::Line(index.get().into()),
        GridLine::Span(tracks) => taffy::style::GridPlacement::Span(tracks.get()),
    }
}

fn placement(value: GridPlacement) -> taffy::geometry::Line<taffy::style::GridPlacement<String>> {
    taffy::geometry::Line {
        start: grid_line(value.start),
        end: grid_line(value.end),
    }
}

#[must_use]
pub fn to_taffy(s: &LayoutStyle) -> taffy::Style {
    let rect = |i: Insets| taffy::geometry::Rect {
        left: LengthPercentage::length(i.left),
        right: LengthPercentage::length(i.right),
        top: LengthPercentage::length(i.top),
        bottom: LengthPercentage::length(i.bottom),
    };
    let is_grid = s.grid_columns.is_some() || s.grid_rows.is_some();
    let display = if is_grid {
        Display::Grid
    } else {
        Display::Flex
    };
    let templates =
        |tracks: &Option<GridTemplate>| tracks.as_ref().map(template).unwrap_or_default();
    let grid_style = (is_grid || !s.grid_column.is_auto() || !s.grid_row.is_auto()).then(|| {
        Box::new(taffy::style::GridStyle {
            grid_template_columns: templates(&s.grid_columns),
            grid_template_rows: templates(&s.grid_rows),
            grid_auto_columns: s.grid_auto_columns.iter().map(|t| track(*t)).collect(),
            grid_auto_rows: s.grid_auto_rows.iter().map(|t| track(*t)).collect(),
            grid_auto_flow: match s.grid_flow {
                GridFlow::Row => GridAutoFlow::Row,
                GridFlow::Column => GridAutoFlow::Column,
                GridFlow::RowDense => GridAutoFlow::RowDense,
                GridFlow::ColumnDense => GridAutoFlow::ColumnDense,
            },
            grid_column: placement(s.grid_column),
            grid_row: placement(s.grid_row),
            ..Default::default()
        })
    });
    taffy::Style {
        display,
        size: taffy::geometry::Size {
            width: extent(s.width),
            height: extent(s.height),
        },
        min_size: taffy::geometry::Size {
            width: bound(s.min_width),
            height: bound(s.min_height),
        },
        max_size: taffy::geometry::Size {
            width: bound(s.max_width),
            height: bound(s.max_height),
        },
        aspect_ratio: s.aspect_ratio,
        order: s.order,
        flex_basis: dimension(s.flex_basis),
        flex_grow: s.flex_grow,
        flex_shrink: s.flex_shrink,
        flex_direction: match s.axis {
            Axis::Row => FlexDirection::Row,
            Axis::Column => FlexDirection::Column,
        },
        flex_wrap: if s.wrap {
            FlexWrap::Wrap
        } else {
            FlexWrap::NoWrap
        },
        align_items: s.align,
        align_self: s.align_self,
        align_content: s.align_content,
        justify_content: s.justify,
        gap: taffy::geometry::Size {
            width: length(s.column_gap.unwrap_or(s.gap)),
            height: length(s.row_gap.unwrap_or(s.gap)),
        },
        padding: rect(s.padding),
        margin: taffy::geometry::Rect {
            left: LengthPercentageAuto::length(s.margin.left),
            right: LengthPercentageAuto::length(s.margin.right),
            top: LengthPercentageAuto::length(s.margin.top),
            bottom: LengthPercentageAuto::length(s.margin.bottom),
        },
        grid: grid_style,
        position: if s.absolute.is_some() {
            Position::Absolute
        } else {
            Position::Relative
        },
        inset: taffy::geometry::Rect {
            left: s
                .absolute
                .and_then(|a| a.left)
                .map_or(LengthPercentageAuto::AUTO, LengthPercentageAuto::length),
            right: s
                .absolute
                .and_then(|a| a.right)
                .map_or(LengthPercentageAuto::AUTO, LengthPercentageAuto::length),
            top: s
                .absolute
                .and_then(|a| a.top)
                .map_or(LengthPercentageAuto::AUTO, LengthPercentageAuto::length),
            bottom: s
                .absolute
                .and_then(|a| a.bottom)
                .map_or(LengthPercentageAuto::AUTO, LengthPercentageAuto::length),
        },
        ..Default::default()
    }
}
