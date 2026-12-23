use aqua_core::{Oklch, Point};
use aqua_reactive::Origin;

use super::typography::{default_via_builder, layout_sugar, stylable};
use super::{Element, ElementKind, NumberArg, Stylable, StyleArg, TypoChain};
use crate::style::{Axis, LayoutStyle, Length, Paint, Style};

/// Scroll builder: scrollable viewport with offset, clipping, interaction.
pub struct Scroll {
    origin: Origin,
    pub(super) style: LayoutStyle,
    pub(super) paint: Paint,
    pub(super) typo: TypoChain,
    pub(super) offset: Point,
    pub(super) preserve_offset: bool,
    children: Vec<Element>,
}

impl Scroll {
    /// Start a scroll builder.
    #[track_caller]
    pub fn builder() -> Self {
        Self {
            origin: Origin::here(),
            style: LayoutStyle::default(),
            paint: Paint::default(),
            typo: TypoChain::default(),
            offset: Point::ZERO,
            preserve_offset: false,
            children: Vec::new(),
        }
    }

    /// Alias for [`Scroll::builder`].
    #[track_caller]
    pub fn new() -> Self {
        Self::builder()
    }

    layout_sugar!();

    /// Scroll offset as a [`Point`].
    pub fn offset(mut self, offset: Point) -> Self {
        self.offset = offset;
        self
    }

    pub fn preserve_offset(mut self, preserve: bool) -> Self {
        self.preserve_offset = preserve;
        self
    }

    /// Scroll offset as an `(x, y)` tuple.
    pub fn offset_xy(mut self, offset: (impl NumberArg, impl NumberArg)) -> Self {
        self.offset = Point::new(offset.0.into_f32(), offset.1.into_f32());
        self
    }

    /// Append a child element.
    pub fn child(mut self, child: impl Into<Element>) -> Self {
        self.children.push(child.into());
        self
    }

    /// Append several children in call order (arrays, `Vec`s, and lazy
    /// iterators all work). Repeated calls append; existing single-child
    /// calls remain valid.
    pub fn children<I, E>(mut self, children: I) -> Self
    where
        I: IntoIterator<Item = E>,
        E: Into<Element>,
    {
        for c in children {
            self.children.push(c.into());
        }
        self
    }

    /// Finish as an [`Element`].
    pub fn build(mut self) -> Element {
        let children = std::mem::take(&mut self.children);
        Element {
            origin: self.origin,
            kind: ElementKind::Scroll(std::boxed::Box::new(self)),
            key: None,
            role: None,
            part: None,
            collection_semantics: None,
            children,
            synth: Vec::new(),
            bindings: Vec::new(),
        }
    }
}

stylable!(Scroll);
default_via_builder!(Scroll);
