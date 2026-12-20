#![forbid(unsafe_code)]

pub mod grid;
pub mod motion;
mod paint;
pub mod timeline;

pub use grid::{
    auto_fill, auto_fit, fr, minmax, repeat, AutoRepeat, AutoTemplate, FixedTrack, GridFlow,
    GridLine, GridPlacement, GridTemplate, GridTrack, Limit, MaxTrack, MinTrack, NonEmpty, Track,
};
pub use paint::PaintValue;

use aqua_core::{CornerRadii, Insets, Oklch, Transform2D};
use aqua_text::TextStyle;
use taffy::style::{AlignContent, AlignItems, AlignSelf, JustifyContent};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Length {
    Px(f32),
    Pct(f32),
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Extent {
    Length(Length),
    MinContent,
    MaxContent,
    FitContent,
}

impl Extent {
    pub const AUTO: Self = Self::Length(Length::Auto);

    #[must_use]
    pub const fn length(self) -> Option<Length> {
        match self {
            Self::Length(length) => Some(length),
            Self::MinContent | Self::MaxContent | Self::FitContent => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Axis {
    #[default]
    Row,
    Column,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    End,
    Center,
    Stretch,
    Baseline,
}
impl From<Align> for AlignItems {
    fn from(value: Align) -> Self {
        match value {
            Align::Start => Self::START,
            Align::End => Self::END,
            Align::Center => Self::CENTER,
            Align::Stretch => Self::STRETCH,
            Align::Baseline => Self::BASELINE,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Justify {
    Start,
    End,
    Center,
    SpaceBetween,
    SpaceEvenly,
    SpaceAround,
}
impl From<Justify> for JustifyContent {
    fn from(value: Justify) -> Self {
        match value {
            Justify::Start => Self::START,
            Justify::End => Self::END,
            Justify::Center => Self::CENTER,
            Justify::SpaceBetween => Self::SPACE_BETWEEN,
            Justify::SpaceEvenly => Self::SPACE_EVENLY,
            Justify::SpaceAround => Self::SPACE_AROUND,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LayoutStyle {
    pub width: Extent,
    pub height: Extent,
    pub min_width: Length,
    pub min_height: Length,
    pub max_width: Length,
    pub max_height: Length,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub axis: Axis,
    pub wrap: bool,
    pub align: AlignItems,
    pub align_self: Option<AlignSelf>,
    pub align_content: AlignContent,
    pub justify: JustifyContent,
    pub flex_basis: Length,
    pub aspect_ratio: Option<f32>,
    pub order: i32,
    pub gap: f32,
    pub column_gap: Option<f32>,
    pub row_gap: Option<f32>,
    pub padding: Insets,
    pub margin: Insets,
    pub grid_columns: Option<GridTemplate>,
    pub grid_rows: Option<GridTemplate>,
    pub grid_auto_columns: Vec<Track>,
    pub grid_auto_rows: Vec<Track>,
    pub grid_flow: GridFlow,
    pub grid_column: GridPlacement,
    pub grid_row: GridPlacement,
    pub absolute: Option<Absolute>,
}

impl Default for LayoutStyle {
    fn default() -> Self {
        Self {
            width: Extent::AUTO,
            height: Extent::AUTO,
            min_width: Length::Auto,
            min_height: Length::Auto,
            max_width: Length::Auto,
            max_height: Length::Auto,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            axis: Axis::Row,
            wrap: false,
            align: AlignItems::STRETCH,
            align_self: None,
            align_content: AlignContent::START,
            justify: JustifyContent::START,
            flex_basis: Length::Auto,
            aspect_ratio: None,
            order: 0,
            gap: 0.0,
            column_gap: None,
            row_gap: None,
            padding: Insets::default(),
            margin: Insets::default(),
            grid_columns: None,
            grid_rows: None,
            grid_auto_columns: Vec::new(),
            grid_auto_rows: Vec::new(),
            grid_flow: GridFlow::Row,
            grid_column: GridPlacement::AUTO,
            grid_row: GridPlacement::AUTO,
            absolute: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Absolute {
    pub left: Option<f32>,
    pub top: Option<f32>,
    pub right: Option<f32>,
    pub bottom: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fill {
    pub color: Oklch,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Border {
    pub width: f32,
    pub color: Oklch,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum FocusRing {
    #[default]
    Auto,
    Custom(Border),
    None,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow {
    pub dx: f32,
    pub dy: f32,
    pub blur: f32,
    pub color: Oklch,
}

pub use aqua_core::scene::{HslaShadowLayer, ShadowLayer};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HslaBorder {
    pub widths: Insets,
    pub color: aqua_core::Hsla,
    pub dashed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClipPath {
    pub size: aqua_core::Size,
    pub commands: std::sync::Arc<[aqua_core::vector::PathCommand]>,
}

impl ClipPath {
    #[must_use]
    pub fn fitted(&self, size: aqua_core::Size) -> Vec<aqua_core::vector::PathCommand> {
        use aqua_core::{vector::PathCommand, Point};
        let sx = size.w / self.size.w.max(1.0e-4);
        let sy = size.h / self.size.h.max(1.0e-4);
        let at = |point: Point| Point::new(point.x * sx, point.y * sy);
        self.commands
            .iter()
            .map(|command| match command {
                PathCommand::Move(to) => PathCommand::Move(at(*to)),
                PathCommand::Line(to) => PathCommand::Line(at(*to)),
                PathCommand::Quadratic { control, to } => PathCommand::Quadratic {
                    control: at(*control),
                    to: at(*to),
                },
                PathCommand::Cubic { first, second, to } => PathCommand::Cubic {
                    first: at(*first),
                    second: at(*second),
                    to: at(*to),
                },
                PathCommand::Arc {
                    radii,
                    rotation_radians,
                    large,
                    sweep,
                    to,
                } => PathCommand::Arc {
                    radii: at(*radii),
                    rotation_radians: *rotation_radians,
                    large: *large,
                    sweep: *sweep,
                    to: at(*to),
                },
                PathCommand::Close => PathCommand::Close,
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Paint {
    pub motion: Option<std::rc::Rc<crate::motion::MotionSpec>>,
    pub timeline: Option<std::rc::Rc<crate::timeline::Timeline>>,
    pub quad_pulse: Option<aqua_core::scene::QuadPulse>,
    pub transform: Option<Transform2D>,
    pub content_blur: Option<f32>,
    pub text_gradient: Option<aqua_core::scene::TextGradient>,
    pub text_color_map: Option<aqua_core::scene::TextColorMap>,
    pub hsl_text_color_map: Option<aqua_core::scene::HslTextColorMap>,
    pub hsl_text_shimmer: Option<aqua_core::scene::HslTextShimmer>,
    pub text_shimmer: Option<aqua_core::scene::TextShimmer>,
    pub fill: Option<Oklch>,
    pub background_paint: Option<aqua_core::BackgroundPaint>,
    pub radius: f32,
    pub corners: Option<CornerRadii>,
    pub border: Option<Border>,
    pub hsla_border: Option<HslaBorder>,
    pub border_widths: Option<Insets>,
    pub border_dashed: bool,
    pub focus_ring: FocusRing,
    pub shadow: Option<Shadow>,
    pub shadows: Vec<ShadowLayer>,
    pub hsla_shadows: Vec<HslaShadowLayer>,
    pub clip: bool,
    pub clip_path: Option<ClipPath>,
    pub opacity: Option<f32>,
}

#[must_use]
pub const fn px(v: f32) -> Length {
    Length::Px(v)
}

#[must_use]
pub const fn pct(p: f32) -> Length {
    Length::Pct(p)
}

#[must_use]
pub const fn auto() -> Length {
    Length::Auto
}

#[must_use]
pub const fn min_content() -> Extent {
    Extent::MinContent
}

#[must_use]
pub const fn max_content() -> Extent {
    Extent::MaxContent
}

#[must_use]
pub const fn fit_content() -> Extent {
    Extent::FitContent
}

pub const fn px_only(len: Length) -> f32 {
    match len {
        Length::Px(v) => v,
        Length::Pct(_) => {
            panic!("Style::padding/margin/radius accept px() only; Pct has no referent here")
        }
        Length::Auto => {
            panic!("Style::padding/margin/radius accept px() only; Auto has no meaning here")
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Typography {
    pub text_style: TextStyle,
    pub font_size: f32,
    pub color: Oklch,
    pub wrap: bool,
}

static ROOT_LETTER_SPACING_BITS: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(f32::NAN.to_bits());

pub fn set_root_letter_spacing_em(spacing: Option<f32>) {
    ROOT_LETTER_SPACING_BITS.store(
        spacing.unwrap_or(f32::NAN).to_bits(),
        std::sync::atomic::Ordering::Relaxed,
    );
}

pub fn root_letter_spacing_em() -> Option<f32> {
    let value = f32::from_bits(ROOT_LETTER_SPACING_BITS.load(std::sync::atomic::Ordering::Relaxed));
    (!value.is_nan()).then_some(value)
}

pub fn with_root_letter_spacing(mut style: TextStyle) -> TextStyle {
    if style.letter_spacing_em.is_none() {
        style.letter_spacing_em = root_letter_spacing_em();
    }
    style
}

impl Default for Typography {
    fn default() -> Self {
        Self {
            text_style: with_root_letter_spacing(TextStyle {
                size_px: 14.0,
                line_height_px: 16.8,
                ..Default::default()
            }),
            font_size: 14.0,
            color: Oklch::WHITE,
            wrap: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Style {
    quad_pulse: Option<Option<aqua_core::scene::QuadPulse>>,
    width: Option<Extent>,
    height: Option<Extent>,
    min_width: Option<Length>,
    min_height: Option<Length>,
    max_width: Option<Length>,
    max_height: Option<Length>,
    flex_grow: Option<f32>,
    flex_shrink: Option<f32>,
    axis: Option<Axis>,
    flex_wrap: Option<bool>,
    align: Option<AlignItems>,
    align_self: Option<Option<AlignSelf>>,
    align_content: Option<AlignContent>,
    justify: Option<JustifyContent>,
    flex_basis: Option<Length>,
    aspect_ratio: Option<Option<f32>>,
    order: Option<i32>,
    gap: Option<f32>,
    column_gap: Option<Option<f32>>,
    row_gap: Option<Option<f32>>,
    padding: Option<Insets>,
    margin: Option<Insets>,
    grid_columns: Option<Option<GridTemplate>>,
    grid_rows: Option<Option<GridTemplate>>,
    grid_auto_columns: Option<Vec<Track>>,
    grid_auto_rows: Option<Vec<Track>>,
    grid_flow: Option<GridFlow>,
    grid_column: Option<GridPlacement>,
    grid_row: Option<GridPlacement>,
    absolute: Option<Option<Absolute>>,
    fill: Option<Option<Oklch>>,
    background_paint: Option<Option<aqua_core::BackgroundPaint>>,
    radius: Option<f32>,
    corners: Option<Option<CornerRadii>>,
    border: Option<Option<Border>>,
    hsla_border: Option<Option<HslaBorder>>,
    border_widths: Option<Option<Insets>>,
    border_dashed: Option<bool>,
    focus_ring: Option<FocusRing>,
    shadow: Option<Option<Shadow>>,
    shadows: Option<Vec<ShadowLayer>>,
    hsla_shadows: Option<Vec<HslaShadowLayer>>,
    clip: Option<bool>,
    clip_path: Option<Option<ClipPath>>,
    opacity: Option<Option<f32>>,
    transform: Option<Option<Transform2D>>,
    content_blur: Option<Option<f32>>,
    timeline: Option<Option<std::rc::Rc<crate::timeline::Timeline>>>,
    text_color_map: Option<Option<aqua_core::scene::TextColorMap>>,
    hsl_text_color_map: Option<Option<aqua_core::scene::HslTextColorMap>>,
    hsl_text_shimmer: Option<Option<aqua_core::scene::HslTextShimmer>>,
    text_shimmer: Option<Option<aqua_core::scene::TextShimmer>>,
    font_size: Option<f32>,
    text_style: Option<TextStyle>,
    text_color: Option<Oklch>,
    hsla_text_color: Option<Option<aqua_core::Hsla>>,
    hsl_text_color: Option<Option<aqua_core::HslTextColor>>,
    text_wrap: Option<bool>,
}

impl Style {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            quad_pulse: None,
            width: None,
            height: None,
            min_width: None,
            min_height: None,
            max_width: None,
            max_height: None,
            flex_grow: None,
            flex_shrink: None,
            axis: None,
            flex_wrap: None,
            align: None,
            align_self: None,
            align_content: None,
            justify: None,
            flex_basis: None,
            aspect_ratio: None,
            order: None,
            gap: None,
            column_gap: None,
            row_gap: None,
            padding: None,
            margin: None,
            grid_columns: None,
            grid_rows: None,
            grid_auto_columns: None,
            grid_auto_rows: None,
            grid_flow: None,
            grid_column: None,
            grid_row: None,
            absolute: None,
            fill: None,
            background_paint: None,
            radius: None,
            corners: None,
            border: None,
            hsla_border: None,
            border_widths: None,
            border_dashed: None,
            focus_ring: None,
            shadow: None,
            shadows: None,
            hsla_shadows: None,
            clip: None,
            clip_path: None,
            opacity: None,
            transform: None,
            content_blur: None,
            timeline: None,
            text_color_map: None,
            hsl_text_color_map: None,
            hsl_text_shimmer: None,
            text_shimmer: None,
            font_size: None,
            text_style: None,
            text_color: None,
            hsla_text_color: None,
            hsl_text_color: None,
            text_wrap: None,
        }
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.quad_pulse.is_none()
            && self.width.is_none()
            && self.height.is_none()
            && self.min_width.is_none()
            && self.min_height.is_none()
            && self.max_width.is_none()
            && self.max_height.is_none()
            && self.flex_grow.is_none()
            && self.flex_shrink.is_none()
            && self.axis.is_none()
            && self.flex_wrap.is_none()
            && self.align.is_none()
            && self.align_self.is_none()
            && self.align_content.is_none()
            && self.justify.is_none()
            && self.flex_basis.is_none()
            && self.aspect_ratio.is_none()
            && self.order.is_none()
            && self.gap.is_none()
            && self.column_gap.is_none()
            && self.row_gap.is_none()
            && self.padding.is_none()
            && self.margin.is_none()
            && self.grid_columns.is_none()
            && self.grid_rows.is_none()
            && self.grid_auto_columns.is_none()
            && self.grid_auto_rows.is_none()
            && self.grid_flow.is_none()
            && self.grid_column.is_none()
            && self.grid_row.is_none()
            && self.absolute.is_none()
            && self.fill.is_none()
            && self.background_paint.is_none()
            && self.radius.is_none()
            && self.corners.is_none()
            && self.border.is_none()
            && self.hsla_border.is_none()
            && self.border_widths.is_none()
            && self.border_dashed.is_none()
            && self.focus_ring.is_none()
            && self.shadow.is_none()
            && self.shadows.is_none()
            && self.hsla_shadows.is_none()
            && self.clip.is_none()
            && self.clip_path.is_none()
            && self.opacity.is_none()
            && self.transform.is_none()
            && self.content_blur.is_none()
            && self.timeline.is_none()
            && self.text_color_map.is_none()
            && self.hsl_text_color_map.is_none()
            && self.hsl_text_shimmer.is_none()
            && self.text_shimmer.is_none()
            && self.text_style.is_none()
            && self.font_size.is_none()
            && self.text_color.is_none()
            && self.hsla_text_color.is_none()
            && self.hsl_text_color.is_none()
            && self.text_wrap.is_none()
    }

    #[must_use]
    pub const fn width(mut self, w: Length) -> Self {
        self.width = Some(Extent::Length(w));
        self
    }

    #[must_use]
    pub const fn width_extent(mut self, w: Extent) -> Self {
        self.width = Some(w);
        self
    }

    #[must_use]
    pub const fn height(mut self, h: Length) -> Self {
        self.height = Some(Extent::Length(h));
        self
    }

    #[must_use]
    pub const fn height_extent(mut self, h: Extent) -> Self {
        self.height = Some(h);
        self
    }

    #[must_use]
    pub const fn min_width(mut self, w: Length) -> Self {
        self.min_width = Some(w);
        self
    }

    #[must_use]
    pub const fn min_height(mut self, h: Length) -> Self {
        self.min_height = Some(h);
        self
    }

    #[must_use]
    pub const fn max_width(mut self, w: Length) -> Self {
        self.max_width = Some(w);
        self
    }

    #[must_use]
    pub const fn max_height(mut self, h: Length) -> Self {
        self.max_height = Some(h);
        self
    }

    #[must_use]
    pub const fn flex_grow(mut self, g: f32) -> Self {
        self.flex_grow = Some(g);
        self
    }

    #[must_use]
    pub const fn flex_shrink(mut self, s: f32) -> Self {
        self.flex_shrink = Some(s);
        self
    }

    #[must_use]
    pub const fn axis(mut self, axis: Axis) -> Self {
        self.axis = Some(axis);
        self
    }

    #[must_use]
    pub const fn row(mut self) -> Self {
        self.axis = Some(Axis::Row);
        self
    }

    #[must_use]
    pub const fn column(mut self) -> Self {
        self.axis = Some(Axis::Column);
        self
    }

    #[must_use]
    pub const fn wrap(mut self, wrap: bool) -> Self {
        self.flex_wrap = Some(wrap);
        self
    }

    #[must_use]
    pub const fn align(mut self, align: AlignItems) -> Self {
        self.align = Some(align);
        self
    }

    #[must_use]
    pub const fn align_self(mut self, align: AlignSelf) -> Self {
        self.align_self = Some(Some(align));
        self
    }

    #[must_use]
    pub const fn clear_align_self(mut self) -> Self {
        self.align_self = Some(None);
        self
    }

    #[must_use]
    pub const fn justify(mut self, justify: JustifyContent) -> Self {
        self.justify = Some(justify);
        self
    }

    #[must_use]
    pub const fn align_content(mut self, align: AlignContent) -> Self {
        self.align_content = Some(align);
        self
    }

    #[must_use]
    pub const fn flex_basis(mut self, basis: Length) -> Self {
        self.flex_basis = Some(basis);
        self
    }

    #[must_use]
    pub const fn aspect_ratio(mut self, width_over_height: f32) -> Self {
        self.aspect_ratio = Some(Some(width_over_height));
        self
    }

    #[must_use]
    pub const fn clear_aspect_ratio(mut self) -> Self {
        self.aspect_ratio = Some(None);
        self
    }

    #[must_use]
    pub const fn order(mut self, order: i32) -> Self {
        self.order = Some(order);
        self
    }

    #[must_use]
    pub const fn gap(mut self, gap: f32) -> Self {
        self.gap = Some(gap);
        self
    }

    #[must_use]
    pub const fn column_gap(mut self, gap: f32) -> Self {
        self.column_gap = Some(Some(gap));
        self
    }

    #[must_use]
    pub const fn clear_column_gap(mut self) -> Self {
        self.column_gap = Some(None);
        self
    }

    #[must_use]
    pub const fn row_gap(mut self, gap: f32) -> Self {
        self.row_gap = Some(Some(gap));
        self
    }

    #[must_use]
    pub const fn clear_row_gap(mut self) -> Self {
        self.row_gap = Some(None);
        self
    }

    #[must_use]
    pub const fn padding(mut self, pad: Length) -> Self {
        self.padding = Some(Insets::uniform(px_only(pad)));
        self
    }

    #[must_use]
    pub const fn padding_insets(mut self, pad: Insets) -> Self {
        self.padding = Some(pad);
        self
    }

    #[must_use]
    pub const fn margin(mut self, m: Length) -> Self {
        self.margin = Some(Insets::uniform(px_only(m)));
        self
    }

    #[must_use]
    pub const fn margin_insets(mut self, m: Insets) -> Self {
        self.margin = Some(m);
        self
    }

    #[must_use]
    pub fn grid_columns<T: Into<GridTrack>>(mut self, tracks: impl IntoIterator<Item = T>) -> Self {
        self.grid_columns = Some(Some(GridTemplate::explicit(tracks)));
        self
    }

    #[must_use]
    pub fn grid_columns_slice<T: Into<GridTrack> + Clone>(mut self, tracks: &[T]) -> Self {
        self.grid_columns = Some(Some(GridTemplate::explicit(tracks.iter().cloned())));
        self
    }

    #[must_use]
    pub fn grid_columns_template(mut self, template: impl Into<GridTemplate>) -> Self {
        self.grid_columns = Some(Some(template.into()));
        self
    }

    #[must_use]
    pub fn clear_grid_columns(mut self) -> Self {
        self.grid_columns = Some(None);
        self
    }

    #[must_use]
    pub fn grid_rows<T: Into<GridTrack>>(mut self, tracks: impl IntoIterator<Item = T>) -> Self {
        self.grid_rows = Some(Some(GridTemplate::explicit(tracks)));
        self
    }

    #[must_use]
    pub fn grid_rows_slice<T: Into<GridTrack> + Clone>(mut self, tracks: &[T]) -> Self {
        self.grid_rows = Some(Some(GridTemplate::explicit(tracks.iter().cloned())));
        self
    }

    #[must_use]
    pub fn grid_rows_template(mut self, template: impl Into<GridTemplate>) -> Self {
        self.grid_rows = Some(Some(template.into()));
        self
    }

    #[must_use]
    pub fn clear_grid_rows(mut self) -> Self {
        self.grid_rows = Some(None);
        self
    }

    #[must_use]
    pub fn grid<C: Into<GridTrack> + Clone, R: Into<GridTrack> + Clone>(
        self,
        columns: &[C],
        rows: &[R],
    ) -> Self {
        self.grid_columns_slice(columns).grid_rows_slice(rows)
    }

    #[must_use]
    pub fn grid_auto_columns<T: Into<Track>>(
        mut self,
        tracks: impl IntoIterator<Item = T>,
    ) -> Self {
        self.grid_auto_columns = Some(tracks.into_iter().map(Into::into).collect());
        self
    }

    #[must_use]
    pub fn grid_auto_rows<T: Into<Track>>(mut self, tracks: impl IntoIterator<Item = T>) -> Self {
        self.grid_auto_rows = Some(tracks.into_iter().map(Into::into).collect());
        self
    }

    #[must_use]
    pub const fn grid_flow(mut self, flow: GridFlow) -> Self {
        self.grid_flow = Some(flow);
        self
    }

    #[must_use]
    pub const fn grid_column(mut self, placement: GridPlacement) -> Self {
        self.grid_column = Some(placement);
        self
    }

    #[must_use]
    pub const fn grid_row(mut self, placement: GridPlacement) -> Self {
        self.grid_row = Some(placement);
        self
    }

    #[must_use]
    pub const fn absolute(mut self, absolute: Absolute) -> Self {
        self.absolute = Some(Some(absolute));
        self
    }

    #[must_use]
    pub const fn absolute_at(
        mut self,
        left: Option<f32>,
        top: Option<f32>,
        right: Option<f32>,
        bottom: Option<f32>,
    ) -> Self {
        self.absolute = Some(Some(Absolute {
            left,
            top,
            right,
            bottom,
        }));
        self
    }

    #[must_use]
    pub const fn clear_absolute(mut self) -> Self {
        self.absolute = Some(None);
        self
    }

    #[must_use]
    pub const fn background(mut self, color: Oklch) -> Self {
        self.background_paint = Some(None);
        self.fill = Some(Some(color));
        self
    }

    #[must_use]
    pub const fn background_paint(mut self, background: aqua_core::BackgroundPaint) -> Self {
        self.fill = Some(None);
        self.background_paint = Some(Some(background));
        self
    }

    pub const fn quad_pulse(mut self, pulse: aqua_core::scene::QuadPulse) -> Self {
        self.quad_pulse = Some(Some(pulse));
        self
    }

    #[must_use]
    pub const fn clear_background(mut self) -> Self {
        self.background_paint = Some(None);
        self.fill = Some(None);
        self
    }

    #[must_use]
    pub const fn radius(mut self, r: Length) -> Self {
        self.radius = Some(px_only(r));
        self
    }

    #[must_use]
    pub const fn corners(mut self, corners: CornerRadii) -> Self {
        self.corners = Some(Some(corners));
        self
    }

    #[must_use]
    pub const fn clear_corners(mut self) -> Self {
        self.corners = Some(None);
        self
    }

    #[must_use]
    pub const fn border(mut self, border: Border) -> Self {
        self.hsla_border = Some(None);
        self.border_widths = Some(None);
        self.border = Some(Some(border));
        self
    }

    #[must_use]
    pub const fn focus_ring(mut self, width: f32, color: Oklch) -> Self {
        self.focus_ring = Some(FocusRing::Custom(Border { width, color }));
        self
    }

    /// Explicitly suppress the default focus ring.
    ///
    /// To avoid WCAG 2.2 Failure F78, only use `clear_focus_ring` when the
    /// control provides an alternative visible focus indicator via
    /// `focus_visible_style` (per WCAG Technique G195).
    #[must_use]
    pub const fn clear_focus_ring(mut self) -> Self {
        self.focus_ring = Some(FocusRing::None);
        self
    }

    pub const fn border_of(mut self, width: f32, color: Oklch) -> Self {
        self.hsla_border = Some(None);
        self.border_widths = Some(None);
        self.border = Some(Some(Border { width, color }));
        self
    }

    #[must_use]
    pub const fn hsla_border(
        mut self,
        widths: Insets,
        color: aqua_core::Hsla,
        dashed: bool,
    ) -> Self {
        self.border = Some(None);
        self.hsla_border = Some(Some(HslaBorder {
            widths,
            color,
            dashed,
        }));
        self
    }

    #[must_use]
    pub const fn border_edges(mut self, widths: Insets, color: Oklch) -> Self {
        self.hsla_border = Some(None);
        self.border_widths = Some(Some(widths));
        self.border = Some(Some(Border { width: 0.0, color }));
        self
    }

    #[must_use]
    pub const fn border_dashed(mut self, dashed: bool) -> Self {
        self.border_dashed = Some(dashed);
        self
    }

    #[must_use]
    pub const fn clear_border(mut self) -> Self {
        self.hsla_border = Some(None);
        self.border_widths = Some(None);
        self.border = Some(None);
        self
    }

    #[must_use]
    pub const fn shadow(mut self, shadow: Shadow) -> Self {
        self.shadow = Some(Some(shadow));
        self
    }

    #[must_use]
    pub const fn shadow_of(mut self, dx: f32, dy: f32, blur: f32, color: Oklch) -> Self {
        self.shadow = Some(Some(Shadow {
            dx,
            dy,
            blur,
            color,
        }));
        self
    }

    #[must_use]
    pub fn shadows(mut self, shadows: Vec<ShadowLayer>) -> Self {
        self.shadow = None;
        self.shadows = Some(shadows);
        self.hsla_shadows = None;
        self
    }

    #[must_use]
    pub fn hsla_shadows(mut self, shadows: Vec<HslaShadowLayer>) -> Self {
        self.shadow = None;
        self.shadows = None;
        self.hsla_shadows = Some(shadows);
        self
    }

    #[must_use]
    pub const fn clear_shadow(mut self) -> Self {
        self.shadow = Some(None);
        self
    }

    #[must_use]
    pub const fn clip(mut self, clip: bool) -> Self {
        self.clip = Some(clip);
        self
    }

    #[must_use]
    pub fn clip_path(mut self, path: ClipPath) -> Self {
        self.clip = Some(true);
        self.clip_path = Some(Some(path));
        self
    }

    pub const fn transform(mut self, transform: Transform2D) -> Self {
        self.transform = Some(Some(transform));
        self
    }

    pub const fn clear_transform(mut self) -> Self {
        self.transform = Some(None);
        self
    }

    pub const fn text_color_map(mut self, map: aqua_core::scene::TextColorMap) -> Self {
        self.hsl_text_shimmer = Some(None);
        self.text_shimmer = Some(None);
        self.hsl_text_color_map = Some(None);
        self.text_color_map = Some(Some(map));
        self
    }

    #[must_use]
    pub const fn hsl_text_color_map(mut self, map: aqua_core::scene::HslTextColorMap) -> Self {
        self.hsl_text_shimmer = Some(None);
        self.text_shimmer = Some(None);
        self.text_color_map = Some(None);
        self.hsl_text_color_map = Some(Some(map));
        self
    }

    pub const fn hsl_text_shimmer(mut self, shimmer: aqua_core::scene::HslTextShimmer) -> Self {
        self.text_color_map = Some(None);
        self.hsl_text_color_map = Some(None);
        self.hsl_text_shimmer = Some(Some(shimmer));
        self.text_shimmer = Some(None);
        self
    }

    #[must_use]
    pub const fn text_shimmer(mut self, shimmer: aqua_core::scene::TextShimmer) -> Self {
        self.text_color_map = Some(None);
        self.hsl_text_color_map = Some(None);
        self.hsl_text_shimmer = Some(None);
        self.text_shimmer = Some(Some(shimmer));
        self
    }

    pub const fn clear_text_color_map(mut self) -> Self {
        self.hsl_text_shimmer = Some(None);
        self.text_shimmer = Some(None);
        self.hsl_text_color_map = Some(None);
        self.text_color_map = Some(None);
        self
    }

    pub const fn content_blur(mut self, radius: f32) -> Self {
        self.content_blur = Some(Some(radius));
        self
    }

    #[must_use]
    pub fn timeline(mut self, timeline: crate::timeline::Timeline) -> Self {
        self.timeline = Some(Some(std::rc::Rc::new(timeline)));
        self
    }

    #[must_use]
    pub fn clear_timeline(mut self) -> Self {
        self.timeline = Some(None);
        self
    }

    #[must_use]
    pub const fn clear_content_blur(mut self) -> Self {
        self.content_blur = Some(None);
        self
    }

    #[must_use]
    pub const fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = Some(Some(opacity));
        self
    }

    #[must_use]
    pub const fn clear_opacity(mut self) -> Self {
        self.opacity = Some(None);
        self
    }

    #[must_use]
    pub const fn font_size(mut self, size: f32) -> Self {
        self.font_size = Some(size);
        self
    }

    #[must_use]
    pub const fn text_color(mut self, color: Oklch) -> Self {
        self.text_color = Some(color);
        self.hsla_text_color = Some(None);
        self.hsl_text_color = Some(None);
        self
    }

    pub const fn hsla_text_color(mut self, color: aqua_core::Hsla) -> Self {
        self.hsla_text_color = Some(Some(color));
        self.hsl_text_color = Some(None);
        self
    }

    pub const fn hsl_text_color(mut self, color: aqua_core::HslTextColor) -> Self {
        self.hsla_text_color = Some(None);
        self.hsl_text_color = Some(Some(color));
        self
    }

    #[inline]
    pub const fn hsl_text_color_opt(&self) -> Option<Option<aqua_core::HslTextColor>> {
        self.hsl_text_color
    }

    #[inline]
    pub const fn hsla_text_color_opt(&self) -> Option<Option<aqua_core::Hsla>> {
        self.hsla_text_color
    }

    #[must_use]
    pub const fn text_wrap(mut self, wrap: bool) -> Self {
        self.text_wrap = Some(wrap);
        self
    }

    #[must_use]
    pub fn text_style(mut self, style: TextStyle) -> Self {
        self.font_size = Some(style.size_px);
        if let Some([hue_degrees, saturation, lightness, alpha]) = style.hsl_color {
            self.hsla_text_color = Some(None);
            self.hsl_text_color = Some(Some(aqua_core::HslTextColor {
                hue_degrees,
                saturation,
                lightness,
                alpha,
            }));
        } else if let Some([h, s, l, a]) = style.hsla_color {
            self.hsla_text_color = Some(Some(aqua_core::Hsla { h, s, l, a }));
            self.hsl_text_color = Some(None);
        }
        self.text_style = Some(style);
        self
    }

    #[inline]
    pub fn text_style_opt(&self) -> Option<&TextStyle> {
        self.text_style.as_ref()
    }

    #[inline]
    pub fn font_size_opt(&self) -> Option<f32> {
        self.font_size
    }

    #[must_use]
    #[inline]
    pub fn text_color_opt(&self) -> Option<Oklch> {
        self.text_color
    }

    #[must_use]
    #[inline]
    pub fn text_wrap_opt(&self) -> Option<bool> {
        self.text_wrap
    }

    pub fn merge(&mut self, other: &Self) {
        macro_rules! take {
            ($f:ident) => {
                if other.$f.is_some() {
                    self.$f = other.$f.clone();
                }
            };
        }
        take!(quad_pulse);
        take!(width);
        take!(height);
        take!(min_width);
        take!(min_height);
        take!(max_width);
        take!(max_height);
        take!(flex_grow);
        take!(flex_shrink);
        take!(axis);
        take!(flex_wrap);
        take!(align);
        take!(align_self);
        take!(align_content);
        take!(justify);
        take!(flex_basis);
        take!(aspect_ratio);
        take!(order);
        take!(gap);
        take!(column_gap);
        take!(row_gap);
        take!(padding);
        take!(margin);
        take!(grid_columns);
        take!(grid_rows);
        take!(grid_auto_columns);
        take!(grid_auto_rows);
        take!(grid_flow);
        take!(grid_column);
        take!(grid_row);
        take!(absolute);
        take!(fill);
        take!(background_paint);
        take!(radius);
        take!(corners);
        take!(border);
        take!(hsla_border);
        take!(border_widths);
        take!(border_dashed);
        take!(focus_ring);
        if other.shadow.is_some() {
            self.shadow = other.shadow;
            self.shadows = None;
            self.hsla_shadows = None;
        } else if let Some(shadows) = &other.shadows {
            self.shadow = None;
            self.shadows = Some(shadows.clone());
            self.hsla_shadows = None;
        } else if let Some(shadows) = &other.hsla_shadows {
            self.shadow = None;
            self.shadows = None;
            self.hsla_shadows = Some(shadows.clone());
        }
        take!(clip);
        take!(clip_path);
        take!(opacity);
        take!(transform);
        take!(content_blur);
        take!(timeline);
        take!(text_color_map);
        take!(hsl_text_color_map);
        take!(hsl_text_shimmer);
        take!(text_shimmer);
        take!(font_size);
        take!(text_style);
        take!(text_color);
        take!(hsla_text_color);
        take!(hsl_text_color);
        take!(text_wrap);
    }

    #[must_use]
    pub fn with(mut self, other: &Self) -> Self {
        self.merge(other);
        self
    }

    #[must_use]
    pub fn compose(styles: &[Style]) -> Style {
        let mut out = Style::new();
        for s in styles {
            out.merge(s);
        }
        out
    }

    #[inline]
    pub fn apply_to(&self, layout: &mut LayoutStyle, paint: &mut Paint) {
        if let Some(v) = self.width {
            layout.width = v;
        }
        if let Some(v) = self.height {
            layout.height = v;
        }
        if let Some(v) = self.min_width {
            layout.min_width = v;
        }
        if let Some(v) = self.min_height {
            layout.min_height = v;
        }
        if let Some(v) = self.max_width {
            layout.max_width = v;
        }
        if let Some(v) = self.max_height {
            layout.max_height = v;
        }
        if let Some(v) = self.flex_grow {
            layout.flex_grow = v;
        }
        if let Some(v) = self.flex_shrink {
            layout.flex_shrink = v;
        }
        if let Some(v) = self.axis {
            layout.axis = v;
        }
        if let Some(v) = self.flex_wrap {
            layout.wrap = v;
        }
        if let Some(v) = self.align {
            layout.align = v;
        }
        if let Some(v) = self.align_self {
            layout.align_self = v;
        }
        if let Some(v) = self.align_content {
            layout.align_content = v;
        }
        if let Some(v) = self.justify {
            layout.justify = v;
        }
        if let Some(v) = self.flex_basis {
            layout.flex_basis = v;
        }
        if let Some(v) = self.aspect_ratio {
            layout.aspect_ratio = v;
        }
        if let Some(v) = self.order {
            layout.order = v;
        }
        if let Some(v) = self.gap {
            layout.gap = v;
        }
        if let Some(v) = self.column_gap {
            layout.column_gap = v;
        }
        if let Some(v) = self.row_gap {
            layout.row_gap = v;
        }
        if let Some(v) = self.padding {
            layout.padding = v;
        }
        if let Some(v) = self.margin {
            layout.margin = v;
        }
        if let Some(v) = self.grid_columns.clone() {
            layout.grid_columns = v;
        }
        if let Some(v) = self.grid_rows.clone() {
            layout.grid_rows = v;
        }
        if let Some(v) = self.grid_auto_columns.clone() {
            layout.grid_auto_columns = v;
        }
        if let Some(v) = self.grid_auto_rows.clone() {
            layout.grid_auto_rows = v;
        }
        if let Some(v) = self.grid_flow {
            layout.grid_flow = v;
        }
        if let Some(v) = self.grid_column {
            layout.grid_column = v;
        }
        if let Some(v) = self.grid_row {
            layout.grid_row = v;
        }
        if let Some(v) = self.absolute {
            layout.absolute = v;
        }
        if let Some(v) = self.quad_pulse {
            paint.quad_pulse = v;
        }
        if let Some(v) = self.fill {
            paint.fill = v;
        }
        if let Some(v) = self.background_paint {
            paint.background_paint = v;
        }
        if let Some(v) = self.radius {
            paint.radius = v;
        }
        if let Some(v) = self.corners {
            paint.corners = v;
        }
        if let Some(v) = self.focus_ring {
            paint.focus_ring = v;
        }
        if let Some(v) = self.border {
            paint.border = v;
        }
        if let Some(v) = self.hsla_border {
            paint.hsla_border = v;
        }
        if let Some(v) = self.border_widths {
            paint.border_widths = v;
        }
        if let Some(v) = self.border_dashed {
            paint.border_dashed = v;
        }
        if let Some(v) = self.shadow {
            paint.shadow = v;
            paint.shadows.clear();
            paint.hsla_shadows.clear();
        } else if let Some(v) = &self.shadows {
            paint.shadow = None;
            paint.shadows = v.clone();
            paint.hsla_shadows.clear();
        } else if let Some(v) = &self.hsla_shadows {
            paint.shadow = None;
            paint.shadows.clear();
            paint.hsla_shadows = v.clone();
        }
        if let Some(v) = self.clip {
            paint.clip = v;
        }
        if let Some(v) = &self.clip_path {
            paint.clip_path = v.clone();
        }
        if let Some(v) = self.transform {
            paint.transform = v;
        }
        if let Some(v) = self.content_blur {
            paint.content_blur = v;
        }
        if let Some(v) = &self.timeline {
            paint.timeline = v.clone();
        }
        if let Some(v) = self.text_color_map {
            paint.text_color_map = v;
        }
        if let Some(v) = self.hsl_text_color_map {
            paint.hsl_text_color_map = v;
        }
        if let Some(v) = self.hsl_text_shimmer {
            paint.hsl_text_shimmer = v;
        }
        if let Some(v) = self.text_shimmer {
            paint.text_shimmer = v;
        }
        if let Some(v) = self.opacity {
            paint.opacity = v;
        }
    }

    #[must_use]
    pub fn resolve_layout(&self) -> LayoutStyle {
        let mut layout = LayoutStyle::default();
        let mut paint = Paint::default();
        self.apply_to(&mut layout, &mut paint);
        layout
    }

    #[must_use]
    pub fn resolve_paint(&self) -> Paint {
        let mut layout = LayoutStyle::default();
        let mut paint = Paint::default();
        self.apply_to(&mut layout, &mut paint);
        paint
    }

    #[must_use]
    pub fn resolve_typography(&self) -> Typography {
        let mut text_style = with_root_letter_spacing(
            self.text_style
                .clone()
                .unwrap_or_else(|| Typography::default().text_style),
        );
        if let Some(color) = self.hsla_text_color {
            text_style.hsla_color = color.map(|c| [c.h, c.s, c.l, c.a]);
        }
        if let Some(color) = self.hsl_text_color {
            text_style.hsl_color =
                color.map(|c| [c.hue_degrees, c.saturation, c.lightness, c.alpha]);
        }
        Typography {
            text_style,
            font_size: self.font_size.unwrap_or(14.0),
            color: self.text_color.unwrap_or(Oklch::WHITE),
            wrap: self.text_wrap.unwrap_or(false),
        }
    }

    pub fn apply_typography(&self, font_size: &mut f32, color: &mut Oklch, wrap: &mut bool) {
        if let Some(v) = self.font_size {
            *font_size = v;
        }
        if let Some(v) = self.text_color {
            *color = v;
        }
        if let Some(v) = self.text_wrap {
            *wrap = v;
        }
    }
}

impl<T: Into<Length>> From<T> for Extent {
    fn from(value: T) -> Self {
        Self::Length(value.into())
    }
}

impl From<i32> for Length {
    fn from(v: i32) -> Self {
        Length::Px(v as f32)
    }
}

impl From<u32> for Length {
    fn from(v: u32) -> Self {
        Length::Px(v as f32)
    }
}

impl From<usize> for Length {
    fn from(v: usize) -> Self {
        Length::Px(v as f32)
    }
}

impl From<f32> for Length {
    fn from(v: f32) -> Self {
        Length::Px(v)
    }
}

impl From<f64> for Length {
    fn from(v: f64) -> Self {
        Length::Px(v as f32)
    }
}

impl From<&str> for Axis {
    fn from(v: &str) -> Self {
        match v {
            "row" => Axis::Row,
            "column" | "col" => Axis::Column,
            other => {
                panic!("aqua-ui: unknown layout axis `{other}` (expected \"row\" or \"column\")")
            }
        }
    }
}

impl From<String> for Axis {
    fn from(v: String) -> Self {
        Axis::from(v.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers_are_const() {
        const W: Length = px(120.0);
        const P: Length = pct(50.0);
        const A: Length = auto();
        assert_eq!(W, Length::Px(120.0));
        assert_eq!(P, Length::Pct(50.0));
        assert_eq!(A, Length::Auto);
        assert_eq!(px_only(px(8.0)), 8.0);
    }

    #[test]
    fn px_only_rejects_pct_and_auto() {
        let before = Style::new().width(px(1.0)).resolve_layout();
        assert_eq!(before.width, Extent::Length(Length::Px(1.0)));
    }

    #[test]
    #[should_panic(expected = "px() only")]
    fn padding_rejects_pct() {
        let _ = Style::new().padding(pct(10.0));
    }

    #[test]
    #[should_panic(expected = "px() only")]
    fn padding_rejects_auto() {
        let _ = Style::new().padding(auto());
    }

    #[test]
    #[should_panic(expected = "px() only")]
    fn margin_rejects_pct() {
        let _ = Style::new().margin(pct(10.0));
    }

    #[test]
    #[should_panic(expected = "px() only")]
    fn radius_rejects_pct() {
        let _ = Style::new().radius(pct(10.0));
    }

    #[test]
    #[should_panic(expected = "px() only")]
    fn radius_rejects_auto() {
        let _ = Style::new().radius(auto());
    }

    #[test]
    fn per_edge_insets_stay_exact() {
        let s = Style::new()
            .padding_insets(Insets::hv(12.0, 4.0))
            .margin_insets(Insets::uniform(2.0));
        let layout = s.resolve_layout();
        assert_eq!(layout.padding, Insets::hv(12.0, 4.0));
        assert_eq!(layout.margin, Insets::uniform(2.0));
    }

    #[test]
    fn empty_style_changes_nothing() {
        assert!(Style::new().is_empty());
        assert_eq!(Style::new(), Style::default());
        let mut layout = LayoutStyle {
            width: Extent::Length(Length::Px(33.0)),
            ..Default::default()
        };
        let mut paint = Paint {
            radius: 7.0,
            ..Default::default()
        };
        Style::new().apply_to(&mut layout, &mut paint);
        assert_eq!(layout.width, Extent::Length(Length::Px(33.0)));
        assert_eq!(paint.radius, 7.0);
    }

    #[test]
    fn const_style_builds_in_const_context() {
        const S: Style = Style::new().clip(true).flex_grow(1.0).gap(8.0);
        assert!(!S.is_empty());
        let paint = S.resolve_paint();
        assert!(paint.clip);
        let layout = S.resolve_layout();
        assert_eq!(layout.flex_grow, 1.0);
        assert_eq!(layout.gap, 8.0);
    }

    #[test]
    fn full_const_chain_with_oklch_new() {
        const S: Style = Style::new()
            .width(px(120.0))
            .height(px(80.0))
            .padding(px(8.0))
            .radius(px(6.0))
            .background(Oklch::new(0.6, 0.1, 250.0))
            .text_color(Oklch::WHITE)
            .font_size(14.0)
            .clip(true);
        assert!(!S.is_empty());
        let layout = S.resolve_layout();
        assert_eq!(layout.width, Extent::Length(Length::Px(120.0)));
        assert_eq!(layout.height, Extent::Length(Length::Px(80.0)));
        assert_eq!(layout.padding, Insets::uniform(8.0));
        let paint = S.resolve_paint();
        assert_eq!(paint.radius, 6.0);
        assert_eq!(paint.fill, Some(Oklch::new(0.6, 0.1, 250.0)));
        assert!(paint.clip);
        let typo = S.resolve_typography();
        assert_eq!(typo.font_size, 14.0);
        assert_eq!(typo.color, Oklch::WHITE);
    }

    #[test]
    fn required_chain_resolves() {
        let s = Style::new()
            .width(px(120.0))
            .height(pct(50.0))
            .padding(px(8.0))
            .radius(px(6.0))
            .background(Oklch::WHITE)
            .text_color(Oklch::BLACK)
            .font_size(14.0)
            .text_wrap(true);
        let layout = s.resolve_layout();
        assert_eq!(layout.width, Extent::Length(Length::Px(120.0)));
        assert_eq!(layout.height, Extent::Length(Length::Pct(50.0)));
        assert_eq!(layout.padding, Insets::uniform(8.0));
        let paint = s.resolve_paint();
        assert_eq!(paint.radius, 6.0);
        assert_eq!(paint.fill, Some(Oklch::WHITE));
        let typo = s.resolve_typography();
        assert_eq!(typo.font_size, 14.0);
        assert_eq!(typo.color, Oklch::BLACK);
        assert!(typo.wrap);
        assert_eq!(s.font_size_opt(), Some(14.0));
        assert_eq!(s.text_color_opt(), Some(Oklch::BLACK));
        assert_eq!(s.text_wrap_opt(), Some(true));
    }

    #[test]
    fn later_partial_overrides_only_set_fields() {
        let base = Style::new()
            .width(px(100.0))
            .gap(4.0)
            .background(Oklch::WHITE);
        let over = Style::new().gap(16.0).text_color(Oklch::BLACK);
        let composed = Style::compose(&[base, over]);
        let layout = composed.resolve_layout();
        assert_eq!(layout.width, Extent::Length(Length::Px(100.0)));
        assert_eq!(layout.gap, 16.0);
        assert_eq!(composed.resolve_paint().fill, Some(Oklch::WHITE));
        assert_eq!(composed.text_color_opt(), Some(Oklch::BLACK));
    }

    #[test]
    fn explicit_none_clears_optional_effects() {
        let s = Style::new()
            .background(Oklch::WHITE)
            .clear_background()
            .border_of(2.0, Oklch::BLACK)
            .clear_border()
            .shadow_of(1.0, 2.0, 3.0, Oklch::BLACK)
            .clear_shadow()
            .opacity(0.5)
            .clear_opacity()
            .corners(CornerRadii::uniform(4.0))
            .clear_corners()
            .align_self(AlignSelf::CENTER)
            .clear_align_self()
            .column_gap(9.0)
            .clear_column_gap()
            .row_gap(9.0)
            .clear_row_gap()
            .grid_columns_slice(&[px(40.0)])
            .clear_grid_columns()
            .grid_rows_slice(&[px(20.0)])
            .clear_grid_rows()
            .absolute_at(Some(1.0), None, None, None)
            .clear_absolute();
        let paint = s.resolve_paint();
        assert_eq!(paint.fill, None);
        assert_eq!(paint.border, None);
        assert_eq!(paint.shadow, None);
        assert_eq!(paint.opacity, None);
        assert_eq!(paint.corners, None);
        let layout = s.resolve_layout();
        assert_eq!(layout.align_self, None);
        assert_eq!(layout.column_gap, None);
        assert_eq!(layout.row_gap, None);
        assert_eq!(layout.grid_columns, None);
        assert_eq!(layout.grid_rows, None);
        assert_eq!(layout.absolute, None);

        let a = Style::new().background(Oklch::WHITE);
        let b = Style::new().clear_background();
        assert_eq!(
            Style::compose(&[a.clone(), b.clone()]).resolve_paint().fill,
            None
        );
        let c = Style::new().background(Oklch::BLACK);
        assert_eq!(
            Style::compose(&[a, b, c]).resolve_paint().fill,
            Some(Oklch::BLACK)
        );
    }

    #[test]
    fn grid_slice_clones_and_applies() {
        let tracks = [px(40.0), auto()];
        let s = Style::new().grid_columns_slice(&tracks);
        assert_eq!(tracks, [Length::Px(40.0), Length::Auto]);
        let layout = s.resolve_layout();
        assert_eq!(
            layout.grid_columns,
            Some(GridTemplate::Explicit(vec![
                GridTrack::Single(Track::px(40.0)),
                GridTrack::Single(Track::AUTO)
            ]))
        );
    }

    #[test]
    fn scalar_styles_leave_grid_storage_unset() {
        let s = Style::compose(&[
            Style::new().width(px(10.0)).clip(true),
            Style::new().background(Oklch::WHITE).font_size(12.0),
        ]);
        let layout = s.resolve_layout();
        assert!(layout.grid_columns.is_none());
        assert!(layout.grid_rows.is_none());
    }
}
