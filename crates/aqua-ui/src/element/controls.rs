use aqua_core::{DisplayItem, Oklch, Point, Rect};
use aqua_reactive::Origin;

use super::typography::{default_via_builder, layout_sugar, stylable};
use super::{
    stamp_origin, Canvas, Container, Element, ElementBinding, ElementKind, NumberArg, Stylable,
    StyleArg, Text, TextSource, TypoChain,
};
use crate::controls::{SelectOption, SliderRange};
use crate::input::Shortcut;
use crate::style::{Align, Axis, Justify, LayoutStyle, Length, Paint, Style};
use crate::theme::{ControlTheme, Part};
use crate::tree::{ActionCallback, ActionEvent, ActionKind};

/// Button builder: a [`Box`] plus activation behavior. There is no separate
/// retained button primitive — changing visuals never drops activation,
/// focus, or accessibility because those live in bindings, not in the kind.
pub struct Button {
    origin: Origin,
    pub(super) style: LayoutStyle,
    pub(super) paint: Paint,
    pub(super) typo: TypoChain,
    shortcuts: Vec<Shortcut>,
    on_activate: Option<ActionCallback>,
    children: Vec<Element>,
}

impl Button {
    #[track_caller]
    pub fn builder() -> Self {
        Self {
            origin: Origin::here(),
            style: LayoutStyle {
                min_width: Length::Px(24.0),
                min_height: Length::Px(24.0),
                height: crate::style::Extent::Length(Length::Px(32.0)),
                padding: aqua_core::Insets::hv(10.0, 0.0).into(),
                align: Align::Center.into(),
                justify: Justify::Center.into(),
                gap: crate::style::Spacing::Px(6.0),
                ..LayoutStyle::default()
            },
            paint: Paint {
                radius: crate::style::Radius::Px(8.0),
                ..Paint::default()
            },
            typo: TypoChain::default(),
            shortcuts: Vec::new(),
            on_activate: None,
            children: Vec::new(),
        }
    }

    /// Alias for [`Button::builder`].
    #[track_caller]
    pub fn new(label: impl TextSource) -> Self {
        Self::builder().child(Text::new(label))
    }

    layout_sugar!();

    pub fn shortcut(mut self, shortcut: Shortcut) -> Self {
        self.shortcuts.push(shortcut);
        self
    }

    /// Activation handler. Runs on pointer activation and on keyboard
    /// Enter/Space while focused. Must be fast and non-blocking; route tree
    /// mutations back through the [`CommandSink`](crate::tree::CommandSink).
    pub fn on_activate(mut self, handler: impl Fn() + 'static) -> Self {
        self.on_activate = Some(std::boxed::Box::new(move |_| handler()));
        self
    }

    /// Activation handler with event data (source node, kind).
    pub fn on_activate_event(mut self, handler: impl Fn(ActionEvent) + 'static) -> Self {
        self.on_activate = Some(std::boxed::Box::new(handler));
        self
    }

    /// Append a child element (usually a label [`Text`]).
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
        let mut bindings = vec![ElementBinding::Focusable];
        bindings.extend(self.shortcuts.drain(..).map(ElementBinding::Accelerator));
        if let Some(on_activate) = self.on_activate.take() {
            bindings.push(ElementBinding::OnAction {
                kind: ActionKind::Activate,
                callback: on_activate,
            });
        }
        Element {
            origin: self.origin,
            kind: ElementKind::Button(std::boxed::Box::new(self)),
            key: None,
            role: None,
            part: Some(Part::Button),
            collection_semantics: None,
            children,
            synth: Vec::new(),
            bindings,
        }
    }
}

pub(crate) fn checkmark(bounds: Rect, color: Oklch) -> Vec<DisplayItem> {
    let drawing = aqua_core::vector::Drawing {
        view_box: Rect::from_edges(0.0, 0.0, 12.0, 12.0),
        paths: vec![aqua_core::vector::PaintedPath::stroke(
            vec![
                aqua_core::vector::PathCommand::Move(Point::new(2.0, 6.5)),
                aqua_core::vector::PathCommand::Line(Point::new(4.8, 9.2)),
                aqua_core::vector::PathCommand::Line(Point::new(10.0, 3.0)),
            ],
            aqua_core::vector::Stroke {
                brush: aqua_core::vector::Brush::Solid(color),
                width: 2.0,
                cap: aqua_core::vector::LineCap::Round,
                join: aqua_core::vector::LineJoin::Round,
                dash: Vec::new(),
                dash_offset: 0.0,
            },
        )],
    };
    vec![DisplayItem::Vector {
        bounds,
        source: aqua_core::vector::VectorSource::Drawing(std::sync::Arc::new(drawing)),
        opacity: 1.0,
    }]
}

/// Checkbox builder: stateless control. `checked` is a *prop* reflecting app
/// state; `on_toggle` notifies the host, which owns the state and re-syncs.
/// No hidden retained value lives in the tree.
pub struct Checkbox {
    origin: Origin,
    pub(super) style: LayoutStyle,
    pub(super) paint: Paint,
    pub(super) typo: TypoChain,
    label: String,
    checked: bool,
    on_toggle: Option<ActionCallback>,
    children: Vec<Element>,
}

impl Checkbox {
    /// Start a checkbox builder. The row gap defaults to 8px (set once
    /// here, so an explicit `gap(0)` or style gap stays exactly as set).
    #[track_caller]
    pub fn builder() -> Self {
        Self {
            origin: Origin::here(),
            style: LayoutStyle {
                min_width: Length::Px(24.0),
                min_height: Length::Px(24.0),
                align: Align::Center.into(),
                gap: crate::style::Spacing::Px(8.0),
                ..LayoutStyle::default()
            },
            paint: Paint::default(),
            typo: TypoChain::default(),
            label: String::new(),
            checked: false,
            on_toggle: None,
            children: Vec::new(),
        }
    }

    /// Start a checkbox builder with its label: `Checkbox::new("done")`.
    #[track_caller]
    pub fn new(label: impl Into<String>) -> Self {
        Self::builder().arg(label)
    }

    layout_sugar!();

    /// Positional label.
    pub fn arg(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    /// Label text.
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    /// Checked state (app-owned; re-sync to update).
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// Toggle notification (host flips its state and re-syncs).
    pub fn on_toggle(mut self, handler: impl Fn() + 'static) -> Self {
        self.on_toggle = Some(std::boxed::Box::new(move |_| handler()));
        self
    }

    /// Append a child element (after the indicator + label).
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

    /// Finish as an [`Element`]. The indicator + label become synthetic
    /// children (real nodes, no bindings needed); `on_toggle` binds to the
    /// row's `Activate` action.
    pub fn build(mut self) -> Element {
        let children = std::mem::take(&mut self.children);
        let mut bindings = vec![
            ElementBinding::Focusable,
            ElementBinding::Checked(self.checked),
        ];
        if let Some(on_toggle) = self.on_toggle.take() {
            bindings.push(ElementBinding::OnAction {
                kind: ActionKind::Activate,
                callback: on_toggle,
            });
        }
        let mut indicator = Container::builder()
            .width(16)
            .height(16)
            .radius(4)
            .align(Align::Center)
            .justify(Justify::Center)
            .style(Style::new().flex_shrink(0.0));
        if self.checked {
            indicator = indicator.child(
                Canvas::builder()
                    .width(12)
                    .height(12)
                    .on_paint(|bounds| checkmark(bounds, ControlTheme::Dark.on_primary()))
                    .build(),
            );
        }
        let mut label = Text::new(self.label.clone());
        if self.typo.wrap == Some(true) {
            label = label.style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)));
        }
        let mut synth = vec![
            indicator.build().part(Part::Check(self.checked)),
            label.build(),
        ];
        stamp_origin(&mut synth, self.origin);
        Element {
            origin: self.origin,
            kind: ElementKind::Checkbox(std::boxed::Box::new(self)),
            key: None,
            role: None,
            part: Some(Part::Label),
            collection_semantics: None,
            children,
            synth,
            bindings,
        }
    }
}

pub struct Slider {
    origin: Origin,
    pub(super) style: LayoutStyle,
    pub(super) paint: Paint,
    pub(super) typo: TypoChain,
    pub(super) value: f64,
    pub(super) range: SliderRange,
    pub(super) on_change: Option<std::rc::Rc<dyn Fn(f64)>>,
    children: Vec<Element>,
}

impl Slider {
    #[track_caller]
    pub fn builder() -> Self {
        Self {
            origin: Origin::here(),
            style: LayoutStyle {
                width: crate::style::Extent::Length(Length::Px(160.0)),
                height: crate::style::Extent::Length(Length::Px(24.0)),
                align: Align::Center.into(),
                padding: aqua_core::Insets::hv(6.0, 0.0).into(),
                ..LayoutStyle::default()
            },
            paint: Paint::default(),
            typo: TypoChain::default(),
            value: 0.0,
            range: SliderRange::default(),
            on_change: None,
            children: Vec::new(),
        }
    }

    #[track_caller]
    pub fn new(value: impl NumberArg) -> Self {
        Self::builder().arg(value)
    }

    layout_sugar!();

    pub fn arg(mut self, value: impl NumberArg) -> Self {
        self.value = value.into_f32() as f64;
        self
    }

    pub fn value(mut self, value: impl NumberArg) -> Self {
        self.value = value.into_f32() as f64;
        self
    }

    pub fn range(mut self, min: f64, max: f64, step: f64) -> Self {
        self.range = SliderRange::new(min, max, step);
        self
    }

    pub fn on_change(mut self, on_change: impl Fn(f64) + 'static) -> Self {
        self.on_change = Some(std::rc::Rc::new(on_change));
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
        let value = self.range.fraction(self.value);
        let thumb = Container::new()
            .width(12)
            .height(12)
            .radius(6)
            .style(Style::new().absolute_at(None, Some(-4.0), Some(-6.0), None))
            .build()
            .part(Part::Thumb);
        let fill = Container::new()
            .width(Length::Pct(value * 100.0))
            .height(4)
            .radius(2)
            .child(thumb)
            .build()
            .part(Part::Progress);
        let track = Container::new()
            .width(Length::Pct(100.0))
            .height(4)
            .radius(2)
            .child(fill)
            .build()
            .part(Part::Track);
        let mut synth = vec![track];
        stamp_origin(&mut synth, self.origin);
        Element {
            origin: self.origin,
            kind: ElementKind::Slider(std::boxed::Box::new(self)),
            key: None,
            role: None,
            part: Some(Part::Slider),
            collection_semantics: None,
            children,
            synth,
            bindings: vec![ElementBinding::Focusable],
        }
    }
}

pub struct Dropdown {
    origin: Origin,
    pub(super) style: LayoutStyle,
    pub(super) paint: Paint,
    pub(super) typo: TypoChain,
    label: String,
    pub(super) options: Vec<SelectOption>,
    pub(super) selected: Option<usize>,
    pub(super) on_select: Option<std::rc::Rc<dyn Fn(usize)>>,
    on_open: Option<ActionCallback>,
    children: Vec<Element>,
}

impl Dropdown {
    #[track_caller]
    pub fn builder() -> Self {
        Self {
            origin: Origin::here(),
            style: LayoutStyle {
                min_width: Length::Px(24.0),
                min_height: Length::Px(24.0),
                height: crate::style::Extent::Length(Length::Px(32.0)),
                align: Align::Center.into(),
                padding: aqua_core::Insets::hv(10.0, 0.0).into(),
                gap: crate::style::Spacing::Px(6.0),
                ..LayoutStyle::default()
            },
            paint: Paint {
                radius: crate::style::Radius::Px(8.0),
                ..Paint::default()
            },
            typo: TypoChain::default(),
            label: String::new(),
            options: Vec::new(),
            selected: None,
            on_select: None,
            on_open: None,
            children: Vec::new(),
        }
    }

    #[track_caller]
    pub fn new(label: impl Into<String>) -> Self {
        Self::builder().arg(label)
    }

    layout_sugar!();

    pub fn arg(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    pub fn options(mut self, options: Vec<SelectOption>) -> Self {
        self.options = options;
        self
    }

    pub fn selected(mut self, selected: usize) -> Self {
        self.selected = Some(selected);
        self
    }

    pub fn on_select(mut self, on_select: impl Fn(usize) + 'static) -> Self {
        self.on_select = Some(std::rc::Rc::new(on_select));
        self
    }

    pub fn on_open(mut self, handler: impl Fn() + 'static) -> Self {
        self.on_open = Some(std::boxed::Box::new(move |_| handler()));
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
        let mut bindings = vec![ElementBinding::Focusable];
        if let Some(on_open) = self.on_open.take() {
            bindings.push(ElementBinding::OnAction {
                kind: ActionKind::Activate,
                callback: on_open,
            });
        }
        let mut synth = Vec::new();
        if let Some(option) = self.selected.and_then(|index| self.options.get(index)) {
            self.label.clone_from(&option.label);
        }
        if !self.label.is_empty() || !self.options.is_empty() {
            synth.push(Text::builder().arg(self.label.clone()).build());
        }
        stamp_origin(&mut synth, self.origin);
        Element {
            origin: self.origin,
            kind: ElementKind::Dropdown(std::boxed::Box::new(self)),
            key: None,
            role: None,
            part: Some(Part::Field),
            collection_semantics: None,
            children,
            synth,
            bindings,
        }
    }
}

pub struct Tabs {
    origin: Origin,
    pub(super) style: LayoutStyle,
    pub(super) paint: Paint,
    pub(super) typo: TypoChain,
    pub(super) tabs: Vec<String>,
    tab_style: std::boxed::Box<Style>,
    selected_tab_style: std::boxed::Box<Style>,
    pub(super) selected: usize,
    pub(super) on_select: Option<std::rc::Rc<dyn Fn(usize)>>,
    children: Vec<Element>,
}

impl Tabs {
    #[track_caller]
    pub fn builder() -> Self {
        Self {
            origin: Origin::here(),
            style: LayoutStyle {
                height: crate::style::Extent::Length(Length::Px(32.0)),
                padding: aqua_core::Insets::uniform(3.0).into(),
                ..LayoutStyle::default()
            },
            paint: Paint {
                radius: crate::style::Radius::Px(8.0),
                ..Paint::default()
            },
            typo: TypoChain::default(),
            tabs: Vec::new(),
            tab_style: std::boxed::Box::new(Style::new()),
            selected_tab_style: std::boxed::Box::new(Style::new()),
            selected: 0,
            on_select: None,
            children: Vec::new(),
        }
    }

    #[track_caller]
    pub fn new() -> Self {
        Self::builder()
    }

    layout_sugar!();

    pub fn tab_style(mut self, style: Style) -> Self {
        self.tab_style = std::boxed::Box::new(style);
        self
    }

    pub fn selected_tab_style(mut self, style: Style) -> Self {
        self.selected_tab_style = std::boxed::Box::new(style);
        self
    }

    pub fn tabs(mut self, tabs: Vec<String>) -> Self {
        self.tabs = tabs;
        self
    }

    pub fn selected(mut self, selected: usize) -> Self {
        self.selected = selected;
        self
    }

    pub fn on_select(mut self, handler: impl Fn(usize) + 'static) -> Self {
        self.on_select = Some(std::rc::Rc::new(handler));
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
        let mut synth = Vec::new();
        for (i, label) in self.tabs.iter().enumerate() {
            let mut tab = Button::builder()
                .height(26)
                .radius(6)
                .style(
                    Style::new()
                        .flex_grow(1.0)
                        .padding_insets(aqua_core::Insets::hv(6.0, 0.0)),
                )
                .style(self.tab_style.as_ref().clone());
            if i == self.selected {
                tab = tab.style(self.selected_tab_style.as_ref().clone());
            }
            if let Some(on_select) = &self.on_select {
                let notify = std::rc::Rc::clone(on_select);
                tab = tab.on_activate(move || notify(i));
            }
            synth.push(
                tab.child(Text::builder().arg(label.clone()).build())
                    .build()
                    .part(Part::Tab(i == self.selected)),
            );
        }
        stamp_origin(&mut synth, self.origin);
        Element {
            origin: self.origin,
            kind: ElementKind::Tabs(std::boxed::Box::new(self)),
            key: None,
            role: None,
            part: Some(Part::Tabs),
            collection_semantics: None,
            children,
            synth,
            bindings: Vec::new(),
        }
    }
}

stylable!(Button);
stylable!(Checkbox);
stylable!(Slider);
stylable!(Dropdown);
stylable!(Tabs);
default_via_builder!(Button);
default_via_builder!(Tabs);
