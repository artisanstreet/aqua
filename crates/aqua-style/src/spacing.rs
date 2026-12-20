use aqua_core::{Insets, Size};

use crate::Length;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Spacing {
    Px(f32),
    Pct(f32),
}

impl Spacing {
    pub const ZERO: Self = Self::Px(0.0);

    #[must_use]
    pub const fn from_length(value: Length) -> Self {
        match value {
            Length::Px(v) => Self::Px(v),
            Length::Pct(p) => Self::Pct(p),
            Length::Auto | Length::MinContent | Length::MaxContent | Length::FitContent => {
                Self::ZERO
            }
        }
    }

    #[must_use]
    pub fn resolve(self, basis: f32) -> f32 {
        match self {
            Self::Px(v) => v,
            Self::Pct(p) => basis * p / 100.0,
        }
    }

    #[must_use]
    pub const fn fixed(self) -> Option<f32> {
        match self {
            Self::Px(v) => Some(v),
            Self::Pct(_) => None,
        }
    }
}

impl Default for Spacing {
    fn default() -> Self {
        Self::ZERO
    }
}

impl From<f32> for Spacing {
    fn from(value: f32) -> Self {
        Self::Px(value)
    }
}

impl From<Length> for Spacing {
    fn from(value: Length) -> Self {
        Self::from_length(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Offset {
    Px(f32),
    Pct(f32),
    Auto,
}

impl Offset {
    pub const ZERO: Self = Self::Px(0.0);

    #[must_use]
    pub const fn from_length(value: Length) -> Self {
        match value {
            Length::Px(v) => Self::Px(v),
            Length::Pct(p) => Self::Pct(p),
            Length::Auto | Length::MinContent | Length::MaxContent | Length::FitContent => {
                Self::Auto
            }
        }
    }

    #[must_use]
    pub const fn fixed(self) -> Option<f32> {
        match self {
            Self::Px(v) => Some(v),
            Self::Pct(_) | Self::Auto => None,
        }
    }
}

impl From<f32> for Offset {
    fn from(value: f32) -> Self {
        Self::Px(value)
    }
}

impl From<Length> for Offset {
    fn from(value: Length) -> Self {
        Self::from_length(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Radius {
    Px(f32),
    Pct(f32),
    Full,
}

impl Radius {
    pub const ZERO: Self = Self::Px(0.0);

    #[must_use]
    pub const fn from_length(value: Length) -> Self {
        match value {
            Length::Px(v) => Self::Px(v),
            Length::Pct(p) => Self::Pct(p),
            Length::Auto | Length::MinContent | Length::MaxContent | Length::FitContent => {
                Self::Full
            }
        }
    }

    #[must_use]
    pub fn resolve(self, size: Size) -> f32 {
        let half_short_side = size.w.min(size.h).max(0.0) / 2.0;
        match self {
            Self::Px(v) => v,
            Self::Pct(p) => (2.0 * half_short_side * p / 100.0).clamp(0.0, half_short_side),
            Self::Full => half_short_side,
        }
    }
}

impl Default for Radius {
    fn default() -> Self {
        Self::ZERO
    }
}

impl From<f32> for Radius {
    fn from(value: f32) -> Self {
        Self::Px(value)
    }
}

impl From<Length> for Radius {
    fn from(value: Length) -> Self {
        Self::from_length(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Edges<T> {
    pub left: T,
    pub right: T,
    pub top: T,
    pub bottom: T,
}

impl<T: Copy> Edges<T> {
    #[must_use]
    pub const fn uniform(value: T) -> Self {
        Self {
            left: value,
            right: value,
            top: value,
            bottom: value,
        }
    }

    #[must_use]
    pub fn map<U>(self, f: impl Fn(T) -> U) -> Edges<U> {
        Edges {
            left: f(self.left),
            right: f(self.right),
            top: f(self.top),
            bottom: f(self.bottom),
        }
    }
}

impl Edges<Spacing> {
    pub const ZERO: Self = Self::uniform(Spacing::ZERO);

    #[must_use]
    pub const fn px(insets: Insets) -> Self {
        Self {
            left: Spacing::Px(insets.left),
            right: Spacing::Px(insets.right),
            top: Spacing::Px(insets.top),
            bottom: Spacing::Px(insets.bottom),
        }
    }

    #[must_use]
    pub fn fixed(self) -> Option<Insets> {
        Some(Insets {
            left: self.left.fixed()?,
            right: self.right.fixed()?,
            top: self.top.fixed()?,
            bottom: self.bottom.fixed()?,
        })
    }

    #[must_use]
    pub fn resolve(self, basis: f32) -> Insets {
        Insets {
            left: self.left.resolve(basis),
            right: self.right.resolve(basis),
            top: self.top.resolve(basis),
            bottom: self.bottom.resolve(basis),
        }
    }
}

impl Edges<Offset> {
    pub const ZERO: Self = Self::uniform(Offset::ZERO);
    pub const AUTO: Self = Self::uniform(Offset::Auto);

    #[must_use]
    pub const fn px(insets: Insets) -> Self {
        Self {
            left: Offset::Px(insets.left),
            right: Offset::Px(insets.right),
            top: Offset::Px(insets.top),
            bottom: Offset::Px(insets.bottom),
        }
    }

    #[must_use]
    pub fn fixed(self) -> Option<Insets> {
        Some(Insets {
            left: self.left.fixed()?,
            right: self.right.fixed()?,
            top: self.top.fixed()?,
            bottom: self.bottom.fixed()?,
        })
    }
}

impl From<Insets> for Edges<Spacing> {
    fn from(value: Insets) -> Self {
        Self::px(value)
    }
}

impl From<Insets> for Edges<Offset> {
    fn from(value: Insets) -> Self {
        Self::px(value)
    }
}
