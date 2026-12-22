use aqua_reactive::{ReadSignal, WriteSignal};

use super::Element;
use crate::input::{EventPhase, InputCallback, InputKind, InputResponse, RoutedEvent, Shortcut};
use crate::style::Style;
use crate::tree::{ActionCallback, ActionKind, CanvasPaintCallback};

pub enum ElementBinding {
    Install(std::rc::Rc<dyn crate::program::MountBinding>),
    Popup {
        options: crate::popup::PopupOptions,
        content: std::rc::Rc<dyn Fn() -> Element>,
    },
    ContextMenu(std::rc::Rc<dyn Fn() -> Element>),
    Tooltip(crate::popup::Tooltip),
    Disabled(bool),
    Focusability(bool),
    KeyboardReleaseActivation,
    TabIndex(i32),
    Label(String),
    Description(String),
    DebugSelector(String),
    ExcludeHitTest,
    Selected(bool),
    Checked(bool),
    Expanded(bool),
    Level(usize),
    AccessHidden,
    Live(aqua_core::LiveRegion),
    Busy(bool),
    Language(String),
    NumericRange(aqua_core::NumericRangeSemantics),
    ActiveDescendant,
    ModalScope,
    InteractionStyle {
        kind: crate::tree::interaction::InteractionStyleKind,
        style: std::boxed::Box<Style>,
    },
    InteractionBool {
        property: crate::tree::interaction::InteractionBoolProperty,
        source: ReadSignal<bool>,
    },
    InteractionValue(ReadSignal<String>),
    ValueText(Option<String>),
    OnInput {
        kind: InputKind,
        phase: EventPhase,
        callback: InputCallback,
    },
    Cursor(aqua_core::CursorIcon),
    Shortcut(Shortcut),
    Accelerator(Shortcut),

    SubscribeText(ReadSignal<String>),

    SubscribeEdit {
        read: ReadSignal<String>,

        write: WriteSignal<String>,
    },

    OnAction {
        kind: ActionKind,

        callback: ActionCallback,
    },

    Focusable,

    Painter(CanvasPaintCallback),
    ContextPainter(crate::tree::ContextCanvasPaintCallback),
    ScrollStablePainter(CanvasPaintCallback),
    Observe(crate::tree::ObserveCallback),
    Prepaint(crate::tree::PrepaintCallback),
}

impl Element {
    pub fn layout_boundary(self, size: aqua_core::Size) -> Self {
        self.install(crate::program::LayoutBoundary(size))
    }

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

    pub(crate) fn install(mut self, binding: impl crate::program::MountBinding + 'static) -> Self {
        self.bindings
            .push(ElementBinding::Install(std::rc::Rc::new(binding)));
        self
    }

    pub fn popup(
        mut self,
        options: crate::popup::PopupOptions,
        content: impl Fn() -> Element + 'static,
    ) -> Self {
        self.bindings.push(ElementBinding::Popup {
            options,
            content: std::rc::Rc::new(content),
        });
        self
    }

    pub fn popup_reactive<D: aqua_reactive::DepTuple>(
        self,
        mut options: crate::popup::PopupOptions,
        deps: D,
        render: impl Fn(D::Values) -> Element + 'static,
    ) -> Self {
        let reactive = crate::popup::ReactivePopup::new(deps, render);
        options.reactive = Some(reactive.clone());
        self.popup(options, move || reactive.initial())
    }

    pub fn context_menu(mut self, content: impl Fn() -> Element + 'static) -> Self {
        self.bindings
            .push(ElementBinding::ContextMenu(std::rc::Rc::new(content)));
        self
    }

    pub fn tooltip(self, delay: f64, content: impl Fn() -> Element + 'static) -> Self {
        self.tooltip_with(delay, crate::motion::Presence::new(), content)
    }

    pub fn tooltip_with(
        mut self,
        delay: f64,
        presence: crate::motion::Presence,
        content: impl Fn() -> Element + 'static,
    ) -> Self {
        self.bindings
            .push(ElementBinding::Tooltip(crate::popup::Tooltip {
                delay,
                content: std::rc::Rc::new(content),
                pointer_anchored: false,
                presence,
            }));
        self
    }

    pub fn pointer_tooltip(mut self, content: impl Fn() -> Element + 'static) -> Self {
        self.bindings
            .push(ElementBinding::Tooltip(crate::popup::Tooltip {
                delay: 0.5,
                content: std::rc::Rc::new(content),
                pointer_anchored: true,
                presence: crate::motion::Presence::new(),
            }));
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.bindings.push(ElementBinding::Disabled(disabled));
        self
    }

    pub fn focusable(mut self, focusable: bool) -> Self {
        self.bindings.push(ElementBinding::Focusability(focusable));
        self
    }

    pub fn tab_index(mut self, tab_index: i32) -> Self {
        self.bindings.push(ElementBinding::TabIndex(tab_index));
        self
    }

    pub fn aria_label(mut self, label: impl Into<String>) -> Self {
        self.bindings.push(ElementBinding::Label(label.into()));
        self
    }

    pub fn aria_description(mut self, description: impl Into<String>) -> Self {
        self.bindings
            .push(ElementBinding::Description(description.into()));
        self
    }

    pub fn debug_selector(mut self, selector: impl Into<String>) -> Self {
        self.bindings
            .push(ElementBinding::DebugSelector(selector.into()));
        self
    }

    pub fn exclude_from_hit_testing(mut self) -> Self {
        self.bindings.push(ElementBinding::ExcludeHitTest);
        self
    }

    pub fn aria_level(mut self, level: usize) -> Self {
        self.bindings.push(ElementBinding::Level(level));
        self
    }

    pub fn aria_hidden(mut self) -> Self {
        self.bindings.push(ElementBinding::AccessHidden);
        self
    }

    pub fn aria_live(mut self, live: aqua_core::LiveRegion) -> Self {
        self.bindings.push(ElementBinding::Live(live));
        self
    }

    pub fn aria_busy(mut self, busy: bool) -> Self {
        self.bindings.push(ElementBinding::Busy(busy));
        self
    }

    pub fn aria_language(mut self, language: impl Into<String>) -> Self {
        self.bindings
            .push(ElementBinding::Language(language.into()));
        self
    }

    pub fn aria_range(mut self, range: aqua_core::NumericRangeSemantics) -> Self {
        self.bindings.push(ElementBinding::NumericRange(range));
        self
    }

    pub fn aria_active_descendant(mut self) -> Self {
        self.bindings.push(ElementBinding::ActiveDescendant);
        self
    }

    pub fn modal_scope(mut self) -> Self {
        self.bindings.push(ElementBinding::ModalScope);
        self
    }

    pub fn on_accessibility_request(
        mut self,
        handler: impl Fn(crate::tree::AccessibilityRequest) + 'static,
    ) -> Self {
        self.bindings.push(ElementBinding::OnAction {
            kind: ActionKind::AccessibilityRequest,
            callback: std::boxed::Box::new(move |event| {
                if let Some(request) = event.request {
                    handler(request);
                }
            }),
        });
        self
    }

    pub fn on_accessibility_context_menu(mut self, handler: impl Fn() + 'static) -> Self {
        self.bindings.push(ElementBinding::OnAction {
            kind: ActionKind::ShowContextMenu,
            callback: std::boxed::Box::new(move |_| handler()),
        });
        self
    }

    pub fn on_accessibility_activate(mut self, handler: impl Fn() + 'static) -> Self {
        self.bindings.push(ElementBinding::OnAction {
            kind: ActionKind::AccessibilityActivate,
            callback: std::boxed::Box::new(move |_| handler()),
        });
        self
    }

    pub fn aria_selected(mut self, selected: bool) -> Self {
        self.bindings.push(ElementBinding::Selected(selected));
        self
    }

    pub fn aria_checked(mut self, checked: bool) -> Self {
        self.bindings.push(ElementBinding::Checked(checked));
        self
    }

    pub fn aria_value(mut self, value: impl Into<String>) -> Self {
        self.bindings
            .push(ElementBinding::ValueText(Some(value.into())));
        self
    }

    pub fn on_input(
        mut self,
        kind: InputKind,
        phase: EventPhase,
        handler: impl Fn(&RoutedEvent) -> InputResponse + 'static,
    ) -> Self {
        self.bindings.push(ElementBinding::OnInput {
            kind,
            phase,
            callback: std::rc::Rc::new(handler),
        });
        self
    }

    pub fn on_hover_change(mut self, handler: impl Fn(bool) + 'static) -> Self {
        let handler = std::rc::Rc::new(handler);
        let enter = std::rc::Rc::clone(&handler);
        self.bindings.push(ElementBinding::OnInput {
            kind: InputKind::PointerEnter,
            phase: EventPhase::Bubble,
            callback: std::rc::Rc::new(move |_| {
                enter(true);
                InputResponse::default()
            }),
        });
        self.bindings.push(ElementBinding::OnInput {
            kind: InputKind::PointerLeave,
            phase: EventPhase::Bubble,
            callback: std::rc::Rc::new(move |_| {
                handler(false);
                InputResponse::default()
            }),
        });
        self
    }

    pub fn on_focus_change(mut self, handler: impl Fn(bool) + 'static) -> Self {
        self.bindings.push(ElementBinding::OnAction {
            kind: ActionKind::FocusChanged,
            callback: std::boxed::Box::new(move |event| {
                if let Some(focused) = event.focused {
                    handler(focused);
                }
            }),
        });
        self
    }

    pub fn hover_signal(self, signal: WriteSignal<bool>) -> Self {
        self.on_hover_change(move |hovered| {
            let _ = signal.try_set(hovered);
        })
    }

    pub fn focus_signal(self, signal: WriteSignal<bool>) -> Self {
        self.on_focus_change(move |focused| {
            let _ = signal.try_set(focused);
        })
    }

    pub fn cursor(mut self, cursor: aqua_core::CursorIcon) -> Self {
        self.bindings.push(ElementBinding::Cursor(cursor));
        self
    }

    pub fn shortcut(mut self, shortcut: Shortcut) -> Self {
        self.bindings.push(ElementBinding::Shortcut(shortcut));
        self
    }

    /// Accessor for the binding walk (bindings are taken exactly once).
    pub(crate) fn bindings_mut(&mut self) -> &mut Vec<ElementBinding> {
        &mut self.bindings
    }
}
