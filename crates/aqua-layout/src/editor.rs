use aqua_core::{Insets, Point, Rect, Size};

use aqua_style::{
    Edges, GridTrack, LayoutStyle, Length, Limit, MaxTrack, MinTrack, Offset, Spacing, Track,
};

pub fn round_half_toward_zero(value: f32) -> f32 {
    (value.abs() - 0.5).ceil().copysign(value)
}

pub fn round_to_device_pixel(logical: f32, scale_factor: f32) -> f32 {
    round_half_toward_zero(logical * scale_factor)
}

pub fn round_stroke_to_device_pixel(logical: f32, scale_factor: f32) -> f32 {
    if logical == 0.0 {
        0.0
    } else {
        round_to_device_pixel(logical.max(0.0), scale_factor).max(1.0)
    }
}

pub fn border_to_taffy(
    widths: Insets,
    scale_factor: f32,
) -> taffy::geometry::Rect<taffy::style::LengthPercentage> {
    let edge = |width| {
        taffy::style::LengthPercentage::length(round_stroke_to_device_pixel(width, scale_factor))
    };
    taffy::geometry::Rect {
        left: edge(widths.left),
        right: edge(widths.right),
        top: edge(widths.top),
        bottom: edge(widths.bottom),
    }
}

pub fn snap_measured_size_to_device_pixels(size: Size, scale_factor: f32) -> Size {
    Size::new(
        (size.w.max(0.0) * scale_factor).ceil(),
        (size.h.max(0.0) * scale_factor).ceil(),
    )
}

pub fn snap_absolute_pair(first: f32, second: f32, scale_factor: f32) -> (f32, f32) {
    let total = first + second;
    if first < 0.0 || second < 0.0 || total == 0.0 {
        return (
            round_to_device_pixel(first, scale_factor),
            round_to_device_pixel(second, scale_factor),
        );
    }
    let total_snapped = round_to_device_pixel(total, scale_factor);
    let first_snapped = total_snapped * (first / total);
    (first_snapped, total_snapped - first_snapped)
}

pub fn snap_absolute_bounds(device_origin: Point, device_size: Size, scale_factor: f32) -> Rect {
    let left = round_half_toward_zero(device_origin.x);
    let top = round_half_toward_zero(device_origin.y);
    let right = round_half_toward_zero(device_origin.x + device_size.w);
    let bottom = round_half_toward_zero(device_origin.y + device_size.h);
    Rect::from_origin_size(
        Point::new(left / scale_factor, top / scale_factor),
        Size::new((right - left) / scale_factor, (bottom - top) / scale_factor),
    )
}

fn length(value: Length, scale_factor: f32) -> Length {
    match value {
        Length::Px(value) => Length::Px(round_to_device_pixel(value, scale_factor)),
        value => value,
    }
}

fn spacing(value: Spacing, scale_factor: f32) -> Spacing {
    match value {
        Spacing::Px(v) => Spacing::Px(round_to_device_pixel(v, scale_factor)),
        Spacing::Pct(p) => Spacing::Pct(p),
    }
}

fn offset(value: Offset, scale_factor: f32) -> Offset {
    match value {
        Offset::Px(v) => Offset::Px(round_to_device_pixel(v, scale_factor)),
        other => other,
    }
}

fn snap_padding_pair(first: Spacing, second: Spacing, scale_factor: f32) -> (Spacing, Spacing) {
    match (first, second) {
        (Spacing::Px(first), Spacing::Px(second)) => {
            let (first, second) = snap_absolute_pair(first, second, scale_factor);
            (Spacing::Px(first), Spacing::Px(second))
        }
        (first, second) => (spacing(first, scale_factor), spacing(second, scale_factor)),
    }
}

fn track(value: Track, scale_factor: f32) -> Track {
    Track {
        min: match value.min {
            MinTrack::Px(v) => MinTrack::Px(round_to_device_pixel(v, scale_factor)),
            other => other,
        },
        max: match value.max {
            MaxTrack::Px(v) => MaxTrack::Px(round_to_device_pixel(v, scale_factor)),
            MaxTrack::FitContent(Limit::Px(v)) => {
                MaxTrack::FitContent(Limit::Px(round_to_device_pixel(v, scale_factor)))
            }
            other => other,
        },
    }
}

fn grid_track(value: &GridTrack, scale_factor: f32) -> GridTrack {
    match value {
        GridTrack::Single(single) => GridTrack::Single(track(*single, scale_factor)),
        GridTrack::Repeat(count, tracks) => GridTrack::Repeat(
            *count,
            tracks.iter().map(|t| track(*t, scale_factor)).collect(),
        ),
    }
}

pub fn to_taffy(style: &LayoutStyle, scale_factor: f32) -> taffy::Style {
    let mut scaled = style.clone();
    scaled.width = length(style.width, scale_factor);
    scaled.height = length(style.height, scale_factor);
    scaled.min_width = length(style.min_width, scale_factor);
    scaled.min_height = length(style.min_height, scale_factor);
    scaled.max_width = length(style.max_width, scale_factor);
    scaled.max_height = length(style.max_height, scale_factor);
    scaled.flex_basis = length(style.flex_basis, scale_factor);
    scaled.gap = spacing(style.gap, scale_factor);
    scaled.column_gap = style.column_gap.map(|v| spacing(v, scale_factor));
    scaled.row_gap = style.row_gap.map(|v| spacing(v, scale_factor));
    scaled.margin = style.margin.map(|v| offset(v, scale_factor));
    scaled.padding = style.padding.map(|v| spacing(v, scale_factor));
    if style.width == Length::Auto {
        (scaled.padding.left, scaled.padding.right) =
            snap_padding_pair(style.padding.left, style.padding.right, scale_factor);
    }
    if style.height == Length::Auto {
        (scaled.padding.top, scaled.padding.bottom) =
            snap_padding_pair(style.padding.top, style.padding.bottom, scale_factor);
    }
    let templates = |tracks: &Option<Vec<GridTrack>>| {
        tracks.as_ref().map(|tracks| {
            tracks
                .iter()
                .map(|template| grid_track(template, scale_factor))
                .collect()
        })
    };
    scaled.grid_columns = templates(&style.grid_columns);
    scaled.grid_rows = templates(&style.grid_rows);
    scaled.grid_auto_columns = style
        .grid_auto_columns
        .iter()
        .map(|t| track(*t, scale_factor))
        .collect();
    scaled.grid_auto_rows = style
        .grid_auto_rows
        .iter()
        .map(|t| track(*t, scale_factor))
        .collect();
    scaled.absolute = style
        .absolute
        .map(|absolute: Edges<Offset>| absolute.map(|v| offset(v, scale_factor)));
    crate::mapping::to_taffy(&scaled)
}
