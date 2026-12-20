use crate::Length;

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
            Length::MinContent => Self::MIN_CONTENT,
            Length::MaxContent => Self::MAX_CONTENT,
            Length::FitContent => Self {
                min: MinTrack::Auto,
                max: MaxTrack::FitContent(Limit::Pct(100.0)),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    Count(u16),
    AutoFill,
    AutoFit,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GridTrack {
    Single(Track),
    Repeat(Repeat, Vec<Track>),
}

impl GridTrack {
    #[must_use]
    pub fn repeat<T: Into<Track>>(count: Repeat, tracks: impl IntoIterator<Item = T>) -> Self {
        Self::Repeat(count, tracks.into_iter().map(Into::into).collect())
    }
}

#[must_use]
pub fn repeat<T: Into<Track>>(count: Repeat, tracks: impl IntoIterator<Item = T>) -> GridTrack {
    GridTrack::repeat(count, tracks)
}

impl From<Track> for GridTrack {
    fn from(value: Track) -> Self {
        Self::Single(value)
    }
}

impl From<Length> for GridTrack {
    fn from(value: Length) -> Self {
        Self::Single(value.into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GridLine {
    #[default]
    Auto,
    Line(i16),
    Span(u16),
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
    pub const fn lines(start: i16, end: i16) -> Self {
        Self {
            start: GridLine::Line(start),
            end: GridLine::Line(end),
        }
    }

    #[must_use]
    pub const fn span(tracks: u16) -> Self {
        Self {
            start: GridLine::Span(tracks),
            end: GridLine::Auto,
        }
    }

    #[must_use]
    pub const fn from_line(start: i16, tracks: u16) -> Self {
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
