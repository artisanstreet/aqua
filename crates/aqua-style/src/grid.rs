use core::num::{NonZeroI16, NonZeroU16};

use crate::{Extent, Length};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Limit {
    Px(f32),
    Pct(f32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MinTrack {
    Px(f32),
    Pct(f32),
    Auto,
    MinContent,
    MaxContent,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MaxTrack {
    Px(f32),
    Pct(f32),
    Fr(f32),
    Auto,
    MinContent,
    MaxContent,
    FitContent(Limit),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Track {
    pub min: MinTrack,
    pub max: MaxTrack,
}

impl Track {
    pub const AUTO: Self = Self {
        min: MinTrack::Auto,
        max: MaxTrack::Auto,
    };
    pub const MIN_CONTENT: Self = Self {
        min: MinTrack::MinContent,
        max: MaxTrack::MinContent,
    };
    pub const MAX_CONTENT: Self = Self {
        min: MinTrack::MaxContent,
        max: MaxTrack::MaxContent,
    };

    #[must_use]
    pub const fn px(value: f32) -> Self {
        Self {
            min: MinTrack::Px(value),
            max: MaxTrack::Px(value),
        }
    }

    #[must_use]
    pub const fn pct(value: f32) -> Self {
        Self {
            min: MinTrack::Pct(value),
            max: MaxTrack::Pct(value),
        }
    }

    #[must_use]
    pub const fn fr(flex: f32) -> Self {
        Self {
            min: MinTrack::Auto,
            max: MaxTrack::Fr(flex),
        }
    }

    #[must_use]
    pub const fn minmax(min: MinTrack, max: MaxTrack) -> Self {
        Self { min, max }
    }

    #[must_use]
    pub const fn fit_content(limit: Limit) -> Self {
        Self {
            min: MinTrack::Auto,
            max: MaxTrack::FitContent(limit),
        }
    }
}

#[must_use]
pub const fn fr(flex: f32) -> Track {
    Track::fr(flex)
}

#[must_use]
pub const fn minmax(min: MinTrack, max: MaxTrack) -> Track {
    Track::minmax(min, max)
}

impl From<Length> for Track {
    fn from(value: Length) -> Self {
        match value {
            Length::Px(v) => Self::px(v),
            Length::Pct(p) => Self::pct(p),
            Length::Auto => Self::AUTO,
        }
    }
}

impl From<Extent> for Track {
    fn from(value: Extent) -> Self {
        match value {
            Extent::Length(length) => length.into(),
            Extent::MinContent => Self::MIN_CONTENT,
            Extent::MaxContent => Self::MAX_CONTENT,
            Extent::FitContent => Self::fit_content(Limit::Pct(100.0)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FixedTrack {
    Exact(Limit),
    AtLeast(Limit, MaxTrack),
    AtMost(MinTrack, Limit),
}

impl FixedTrack {
    #[must_use]
    pub const fn px(value: f32) -> Self {
        Self::Exact(Limit::Px(value))
    }

    #[must_use]
    pub const fn pct(value: f32) -> Self {
        Self::Exact(Limit::Pct(value))
    }

    #[must_use]
    pub const fn track(self) -> Track {
        match self {
            Self::Exact(Limit::Px(v)) => Track::px(v),
            Self::Exact(Limit::Pct(p)) => Track::pct(p),
            Self::AtLeast(min, max) => Track {
                min: match min {
                    Limit::Px(v) => MinTrack::Px(v),
                    Limit::Pct(p) => MinTrack::Pct(p),
                },
                max,
            },
            Self::AtMost(min, max) => Track {
                min,
                max: match max {
                    Limit::Px(v) => MaxTrack::Px(v),
                    Limit::Pct(p) => MaxTrack::Pct(p),
                },
            },
        }
    }
}

impl From<FixedTrack> for Track {
    fn from(value: FixedTrack) -> Self {
        value.track()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NonEmpty<T> {
    pub first: T,
    pub rest: Vec<T>,
}

impl<T> NonEmpty<T> {
    #[must_use]
    pub fn new(first: T, rest: Vec<T>) -> Self {
        Self { first, rest }
    }

    #[must_use]
    pub fn from_array<const N: usize>(items: [T; N]) -> Self {
        const { assert!(N > 0, "a track repetition needs at least one track") };
        let mut items = items.into_iter();
        let first = items
            .next()
            .expect("invariant: the array has at least one item");
        Self {
            first,
            rest: items.collect(),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        core::iter::once(&self.first).chain(self.rest.iter())
    }

    #[must_use]
    pub fn map<U>(&self, f: impl Fn(&T) -> U) -> NonEmpty<U> {
        NonEmpty {
            first: f(&self.first),
            rest: self.rest.iter().map(f).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum GridTrack {
    Single(Track),
    Repeat(NonZeroU16, NonEmpty<Track>),
}

impl GridTrack {
    #[must_use]
    pub fn repeat<T: Into<Track>, const N: usize>(count: NonZeroU16, tracks: [T; N]) -> Self {
        Self::Repeat(count, NonEmpty::from_array(tracks.map(Into::into)))
    }
}

#[must_use]
pub fn repeat<T: Into<Track>, const N: usize>(count: NonZeroU16, tracks: [T; N]) -> GridTrack {
    GridTrack::repeat(count, tracks)
}

impl From<Track> for GridTrack {
    fn from(value: Track) -> Self {
        Self::Single(value)
    }
}

impl From<FixedTrack> for GridTrack {
    fn from(value: FixedTrack) -> Self {
        Self::Single(value.track())
    }
}

impl From<Length> for GridTrack {
    fn from(value: Length) -> Self {
        Self::Single(value.into())
    }
}

impl From<Extent> for GridTrack {
    fn from(value: Extent) -> Self {
        Self::Single(value.into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoRepeat {
    Fill,
    Fit,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AutoTemplate {
    pub before: Vec<FixedTrack>,
    pub repeat: AutoRepeat,
    pub tracks: NonEmpty<FixedTrack>,
    pub after: Vec<FixedTrack>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GridTemplate {
    Explicit(Vec<GridTrack>),
    Auto(AutoTemplate),
}

impl GridTemplate {
    #[must_use]
    pub fn explicit<T: Into<GridTrack>>(tracks: impl IntoIterator<Item = T>) -> Self {
        Self::Explicit(tracks.into_iter().map(Into::into).collect())
    }
}

#[must_use]
pub fn auto_fill<const N: usize>(tracks: [FixedTrack; N]) -> GridTemplate {
    GridTemplate::Auto(AutoTemplate {
        before: Vec::new(),
        repeat: AutoRepeat::Fill,
        tracks: NonEmpty::from_array(tracks),
        after: Vec::new(),
    })
}

#[must_use]
pub fn auto_fit<const N: usize>(tracks: [FixedTrack; N]) -> GridTemplate {
    GridTemplate::Auto(AutoTemplate {
        before: Vec::new(),
        repeat: AutoRepeat::Fit,
        tracks: NonEmpty::from_array(tracks),
        after: Vec::new(),
    })
}

impl<T: Into<GridTrack>> From<Vec<T>> for GridTemplate {
    fn from(value: Vec<T>) -> Self {
        Self::explicit(value)
    }
}

impl From<AutoTemplate> for GridTemplate {
    fn from(value: AutoTemplate) -> Self {
        Self::Auto(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GridLine {
    #[default]
    Auto,
    Line(NonZeroI16),
    Span(NonZeroU16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GridPlacement {
    pub start: GridLine,
    pub end: GridLine,
}

impl GridPlacement {
    pub const AUTO: Self = Self {
        start: GridLine::Auto,
        end: GridLine::Auto,
    };

    #[must_use]
    pub const fn lines(start: NonZeroI16, end: NonZeroI16) -> Self {
        Self {
            start: GridLine::Line(start),
            end: GridLine::Line(end),
        }
    }

    #[must_use]
    pub const fn span(tracks: NonZeroU16) -> Self {
        Self {
            start: GridLine::Span(tracks),
            end: GridLine::Auto,
        }
    }

    #[must_use]
    pub const fn from_line(start: NonZeroI16, tracks: NonZeroU16) -> Self {
        Self {
            start: GridLine::Line(start),
            end: GridLine::Span(tracks),
        }
    }

    #[must_use]
    pub const fn is_auto(&self) -> bool {
        matches!(self.start, GridLine::Auto) && matches!(self.end, GridLine::Auto)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GridFlow {
    #[default]
    Row,
    Column,
    RowDense,
    ColumnDense,
}
