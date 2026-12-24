use aqua_core::Oklch;
use aqua_reactive::{Origin, ReadSignal};

use super::typography::{default_via_builder, layout_sugar, stylable};
use super::{
    layout, Element, ElementBinding, ElementKind, NumberArg, Stylable, StyleArg, TypoChain,
};
use crate::controls::Control;
use crate::style::{Axis, LayoutStyle, Length, Paint, PaintValue, Style};

/// Box (container) builder. `Container::builder()` starts it; `.build()` finishes.
/// `Container::new()` is the same starting point (canonical builders stay).
pub struct Container {
    origin: Origin,
    control: Option<std::boxed::Box<Control>>,
    style: LayoutStyle,
    paint: Paint,
    typo: TypoChain,
    bindings: Vec<ElementBinding>,
    children: Vec<Element>,
}

pub(super) struct BoxProperties {
    pub(super) control: Option<std::boxed::Box<Control>>,
    pub(super) style: std::rc::Rc<LayoutStyle>,
    pub(super) paint: PaintValue,
    pub(super) typo: Option<std::boxed::Box<TypoChain>>,
}

impl From<Container> for BoxProperties {
    #[inline]
    fn from(builder: Container) -> Self {
        Self {
            control: builder.control,
            style: layout::intern(builder.style),
            paint: builder.paint.into(),
            typo: (builder.typo != TypoChain::default())
                .then(|| std::boxed::Box::new(builder.typo)),
        }
    }
}

impl BoxProperties {
    pub(super) fn apply(&mut self, style: &dyn StyleArg) {
        let mut builder = Container {
            origin: Origin::here(),
            control: self.control.take(),
            style: self.style.as_ref().clone(),
            paint: std::mem::take(&mut self.paint).into(),
            typo: self.typo.take().map(|typo| *typo).unwrap_or_default(),
            bindings: Vec::new(),
            children: Vec::new(),
        };
        style.apply(&mut builder);
        *self = builder.into();
    }
}

impl Container {
    #[track_caller]
    #[inline]
    pub fn column() -> Self {
        Self::new().layout(Axis::Column)
    }

    #[track_caller]
    #[inline]
    pub fn row() -> Self {
        Self::new().layout(Axis::Row)
    }

    #[track_caller]
    #[inline]
    pub fn builder() -> Self {
        Self {
            origin: Origin::here(),
            control: None,
            style: LayoutStyle::default(),
            paint: Paint::default(),
            typo: TypoChain::default(),
            bindings: Vec::new(),
            children: Vec::new(),
        }
    }

    /// Alias for [`Box::builder`].
    #[track_caller]
    #[inline]
    pub fn new() -> Self {
        Self::builder()
    }

    pub fn control(mut self, control: Control) -> Self {
        self.control = Some(std::boxed::Box::new(control));
        self
    }

    layout_sugar!();

    pub fn bind<T: Clone + 'static, P: crate::program::Property<T>>(
        mut self,
        property: P,
        source: ReadSignal<T>,
    ) -> Self {
        self.bindings.push(ElementBinding::Install(std::rc::Rc::new(
            crate::program::Binding::new(source, property),
        )));
        self
    }

    /// Append a child element.
    pub fn child(mut self, child: impl Into<Element>) -> Self {
        self.children.push(child.into());
        self
    }

    pub fn children<I, E>(mut self, children: I) -> Self
    where
        I: IntoIterator<Item = E>,
        E: Into<Element>,
    {
        self.children.extend(children.into_iter().map(Into::into));
        self
    }

    /// Finish as an [`Element`].
    #[inline]
    pub fn build(mut self) -> Element {
        let children = std::mem::take(&mut self.children);
        let bindings = std::mem::take(&mut self.bindings);
        Element {
            origin: self.origin,
            kind: ElementKind::Box(std::boxed::Box::new(self.into())),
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

pub struct Dynamic {
    origin: Origin,
    pub(super) style: LayoutStyle,
    pub(super) paint: Paint,
    pub(super) typo: TypoChain,
    pub(super) source: Option<ReadSignal<String>>,
    children: Vec<Element>,
}

impl Dynamic {
    #[track_caller]
    pub fn builder() -> Self {
        Self {
            origin: Origin::here(),
            style: LayoutStyle::default(),
            paint: Paint::default(),
            typo: TypoChain::default(),
            source: None,
            children: Vec::new(),
        }
    }

    #[track_caller]
    pub fn new(source: ReadSignal<String>) -> Self {
        Self::builder().value(source)
    }

    layout_sugar!();

    pub fn value(mut self, source: ReadSignal<String>) -> Self {
        self.source = Some(source);
        self
    }

    pub fn font_size(mut self, size: impl NumberArg) -> Self {
        self.typo.font_size = Some(size.into_f32());
        self
    }

    pub fn text_color(mut self, color: Oklch) -> Self {
        self.typo.color = Some(color);
        self
    }

    pub fn text_wrap(mut self, wrap: bool) -> Self {
        self.typo.wrap = Some(wrap);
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
        let mut bindings = Vec::new();
        if let Some(source) = &self.source {
            bindings.push(ElementBinding::SubscribeText(*source));
        }
        Element {
            origin: self.origin,
            kind: ElementKind::Dynamic(std::boxed::Box::new(self)),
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

pub struct Fragment {
    pub(super) origin: Origin,
    pub(super) children: Vec<Element>,
}

impl Fragment {
    #[track_caller]
    pub fn builder() -> Self {
        Self {
            origin: Origin::here(),
            children: Vec::new(),
        }
    }

    #[track_caller]
    pub fn new() -> Self {
        Self::builder()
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

    #[track_caller]
    pub fn from_nodes<I, E>(iter: I) -> Fragment
    where
        I: IntoIterator<Item = E>,
        E: Into<Element>,
    {
        Fragment {
            origin: Origin::here(),
            children: iter.into_iter().map(Into::into).collect(),
        }
    }

    pub fn build(self) -> Element {
        Element {
            origin: self.origin,
            kind: ElementKind::Fragment,
            key: None,
            role: None,
            part: None,
            collection_semantics: None,
            children: self.children,
            synth: Vec::new(),
            bindings: Vec::new(),
        }
    }
}

stylable!(Container);
stylable!(Dynamic);
default_via_builder!(Container);
default_via_builder!(Fragment);
