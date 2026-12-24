use aqua_core::{DisplayItem, Oklch, Rect, ViewportId};
use aqua_reactive::Origin;

use super::typography::{default_via_builder, layout_sugar, stylable};
use super::{Element, ElementBinding, ElementKind, NumberArg, Stylable, StyleArg, TypoChain};
use crate::style::{Axis, LayoutStyle, Length, Paint, Style};
use crate::tree::CanvasPaintCallback;

/// Canvas builder: application custom drawing integrated with layout.
/// The painter receives committed bounds and returns scene ops; it cannot
/// reach back into the tree (no reentrancy by signature).
pub struct Canvas {
    origin: Origin,
    pub(super) style: LayoutStyle,
    pub(super) paint: Paint,
    pub(super) typo: TypoChain,
    painter: Option<CanvasPaintCallback>,
    scroll_stable: bool,
    context_painter: Option<crate::tree::ContextCanvasPaintCallback>,
    prepaint: Option<crate::tree::PrepaintCallback>,
    observer: Option<crate::tree::ObserveCallback>,
    children: Vec<Element>,
}

impl Canvas {
    /// Start a canvas builder.
    #[track_caller]
    pub fn builder() -> Self {
        Self {
            origin: Origin::here(),
            style: LayoutStyle::default(),
            paint: Paint::default(),
            typo: TypoChain::default(),
            painter: None,
            scroll_stable: false,
            context_painter: None,
            prepaint: None,
            observer: None,
            children: Vec::new(),
        }
    }

    /// Alias for [`Canvas::builder`].
    #[track_caller]
    pub fn new() -> Self {
        Self::builder()
    }

    layout_sugar!();

    /// Positional painter: `Canvas(|bounds| vec![...])`.
    pub fn arg(mut self, painter: impl Fn(Rect) -> Vec<DisplayItem> + 'static) -> Self {
        self.context_painter = None;
        self.painter = Some(std::boxed::Box::new(painter));
        self
    }

    /// Register the painter (`None` at the tree = reserve layout, emit nothing).
    pub fn on_paint(mut self, painter: impl Fn(Rect) -> Vec<DisplayItem> + 'static) -> Self {
        self.context_painter = None;
        self.painter = Some(std::boxed::Box::new(painter));
        self
    }

    pub fn on_observe(
        mut self,
        callback: impl Fn(&crate::tree::UiTree, aqua_core::NodeId) + 'static,
    ) -> Self {
        self.observer = Some(std::boxed::Box::new(callback));
        self
    }

    pub fn scroll_stable(mut self) -> Self {
        self.scroll_stable = true;
        self
    }

    pub fn on_paint_context(
        mut self,
        painter: impl Fn(crate::tree::CanvasPaintContext<'_>) -> Vec<DisplayItem> + 'static,
    ) -> Self {
        self.painter = None;
        self.context_painter = Some(std::boxed::Box::new(painter));
        self
    }

    pub fn on_prepaint(
        mut self,
        callback: impl Fn(&crate::tree::UiTree, aqua_core::NodeId) + 'static,
    ) -> Self {
        self.prepaint = Some(std::boxed::Box::new(callback));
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
        let mut bindings = Vec::new();
        if let Some(painter) = self.painter.take() {
            bindings.push(match self.scroll_stable {
                true => ElementBinding::ScrollStablePainter(painter),
                false => ElementBinding::Painter(painter),
            });
        }
        if let Some(painter) = self.context_painter.take() {
            bindings.push(ElementBinding::ContextPainter(painter));
        }
        if let Some(prepaint) = self.prepaint.take() {
            bindings.push(ElementBinding::Prepaint(prepaint));
        }
        if let Some(observer) = self.observer.take() {
            bindings.push(ElementBinding::Observe(observer));
        }
        Element {
            origin: self.origin,
            kind: ElementKind::Canvas(std::boxed::Box::new(self)),
            key: None,
            role: None,
            part: None,
            collection_semantics: None,
            children,
            synth: Vec::new(),
            bindings,
        }
    }
}

/// Viewport3D builder: programmable GPU content under ordinary UI layout.
/// Custom renderers plug in through the render extension contract (media3d
/// owner); this builder only names the viewport and external layer.
pub struct Viewport3D {
    origin: Origin,
    pub(super) style: LayoutStyle,
    pub(super) paint: Paint,
    pub(super) typo: TypoChain,
    pub(super) viewport: Option<ViewportId>,
    pub(super) layer: Option<u64>,
    children: Vec<Element>,
}

impl Viewport3D {
    /// Start a viewport builder.
    #[track_caller]
    pub fn builder() -> Self {
        Self {
            origin: Origin::here(),
            style: LayoutStyle::default(),
            paint: Paint::default(),
            typo: TypoChain::default(),
            viewport: None,
            layer: None,
            children: Vec::new(),
        }
    }

    /// Alias for [`Viewport3D::builder`].
    #[track_caller]
    pub fn new() -> Self {
        Self::builder()
    }

    layout_sugar!();

    pub fn pass(mut self, pass: aqua_core::shader::CustomPass) -> Self {
        let canvas = Canvas::new()
            .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
            .on_paint(move |bounds| vec![pass.draw(bounds)]);
        self.children.insert(0, canvas.into());
        self
    }

    /// Viewport identity.
    pub fn viewport(mut self, viewport: ViewportId) -> Self {
        self.viewport = Some(viewport);
        self
    }

    /// External layer key (`None` = nothing to composite yet).
    pub fn layer(mut self, layer: u64) -> Self {
        self.layer = Some(layer);
        self
    }

    /// Append a child element (UI overlays above the viewport).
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
            kind: ElementKind::Viewport3D(std::boxed::Box::new(self)),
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

stylable!(Canvas);
stylable!(Viewport3D);
default_via_builder!(Canvas);
default_via_builder!(Viewport3D);
