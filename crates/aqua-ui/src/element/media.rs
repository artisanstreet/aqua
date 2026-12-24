use aqua_core::{Oklch, Point, Rect};
use aqua_reactive::Origin;

use super::typography::{layout_sugar, stylable};
use super::{Element, ElementKind, NumberArg, Stylable, StyleArg, TypoChain};
use crate::style::{Axis, LayoutStyle, Length, Paint, Style};

pub struct Media {
    origin: Origin,
    pub(super) style: LayoutStyle,
    pub(super) paint: Paint,
    pub(super) typo: TypoChain,
    pub(super) image: Option<aqua_core::ImageRef>,
    pub(super) opacity: f32,
    pub(super) fit: aqua_core::image::ImageFit,
    pub(super) position: Point,
    pub(super) source: Rect,
    children: Vec<Element>,
}

impl Media {
    #[track_caller]
    pub fn builder() -> Self {
        Self {
            origin: Origin::here(),
            style: LayoutStyle::default(),
            paint: Paint::default(),
            typo: TypoChain::default(),
            image: None,
            opacity: 1.0,
            fit: aqua_core::image::ImageFit::Fill,
            position: Point::new(0.5, 0.5),
            source: Rect::from_edges(0.0, 0.0, 1.0, 1.0),
            children: Vec::new(),
        }
    }

    #[track_caller]
    pub fn new(image: impl Into<aqua_core::ImageRef>) -> Self {
        Self::builder().arg(image)
    }

    layout_sugar!();

    pub fn arg(mut self, image: impl Into<aqua_core::ImageRef>) -> Self {
        self.image = Some(image.into());
        self
    }

    pub fn image(mut self, image: impl Into<aqua_core::ImageRef>) -> Self {
        self.image = Some(image.into());
        self
    }

    pub fn fit(mut self, fit: aqua_core::image::ImageFit) -> Self {
        self.fit = fit;
        self
    }

    pub fn position(mut self, position: Point) -> Self {
        self.position = position;
        self
    }

    pub fn source_rect(mut self, source: Rect) -> Self {
        self.source = source;
        self
    }

    pub fn child(mut self, child: impl Into<Element>) -> Self {
        self.children.push(child.into());
        self
    }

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

    pub fn build(mut self) -> Element {
        let children = std::mem::take(&mut self.children);
        Element {
            origin: self.origin,
            kind: ElementKind::Media(std::boxed::Box::new(self)),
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

stylable!(Media);
