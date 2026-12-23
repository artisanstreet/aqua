use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use aqua_core::{Insets, NodeId, Point, Rect, Role};
use aqua_ui::{
    binding::View,
    controls::{Control, ControlRequest},
    element::{lower_specs, ui, Element},
    overlay::{CloseReason, OverlayId},
    overlay_host::{HostError, PopupRequest},
    style::{px, Axis, Style},
    tree::UiCommand,
};

use super::Runtime;

pub use aqua_ui::popup::{PopupFocus, PopupOptions, TooltipTrigger};

const TOOLTIP_CLOSE_GRACE: f64 = 0.2;

#[derive(Debug)]
pub enum PopupError {
    Disposed,
    Content(String),
    Host(HostError),
}

impl fmt::Display for PopupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disposed => formatter.write_str("runtime is disposed"),
            Self::Content(error) => formatter.write_str(error),
            Self::Host(error) => write!(formatter, "popup host failed: {error:?}"),
        }
    }
}

impl std::error::Error for PopupError {}

#[derive(Default, Clone, Copy)]
pub(super) struct TooltipSources {
    focus: bool,
    pointer: bool,
    portal: bool,
}

impl TooltipSources {
    fn set(&mut self, trigger: TooltipTrigger, value: bool) {
        match trigger {
            TooltipTrigger::Pointer => self.pointer = value,
            TooltipTrigger::Focus => self.focus = value,
        }
    }

    fn active(self) -> bool {
        self.focus || self.pointer || self.portal
    }
}

#[derive(Default)]
pub(super) enum TooltipState {
    #[default]
    Idle,
    Armed {
        owner: NodeId,
        show_at: f64,
        tooltip: aqua_ui::popup::Tooltip,
        source: TooltipSources,
    },
    Open {
        owner: NodeId,
        overlay: OverlayId,
        root: NodeId,
        source: TooltipSources,
    },
    Closing {
        owner: NodeId,
        overlay: OverlayId,
        root: NodeId,
        source: TooltipSources,
        close_at: f64,
    },
}

pub(super) struct BoundPopup {
    pub(super) view: View,
    owner: Option<NodeId>,
    kind: aqua_ui::overlay::OverlayKind,
    on_close: Option<Rc<dyn Fn(CloseReason)>>,
    pending: aqua_ui::popup::PendingPopup,
}

#[derive(Default)]
pub(super) struct OverlayState {
    pub(super) tooltip: TooltipState,
    pub(super) bound_popups: HashMap<OverlayId, BoundPopup>,
    pub(super) select_popups: HashMap<NodeId, OverlayId>,
    insets: Insets,
    beside: Option<Insets>,
}

impl Runtime {
    #[must_use]
    pub fn overlay_area(&self) -> Rect {
        self.inside(self.overlays.insets)
    }

    fn inside(&self, insets: Insets) -> Rect {
        let Insets {
            left,
            right,
            top,
            bottom,
        } = insets;
        Rect {
            x: left,
            y: top,
            w: (self.viewport.w - left - right).max(0.0),
            h: (self.viewport.h - top - bottom).max(0.0),
        }
    }

    pub fn set_overlay_insets(&mut self, insets: Insets) {
        self.set_overlay_insets_beside(insets, None);
    }

    pub fn set_overlay_insets_beside(&mut self, insets: Insets, beside: Option<Insets>) {
        if insets != self.overlays.insets || beside != self.overlays.beside {
            self.overlays.insets = insets;
            self.overlays.beside = beside;
            self.place_overlay_areas();
        }
    }

    pub(super) fn place_overlay_areas(&mut self) {
        let area = self.overlay_area();
        let beside = self.overlays.beside.map(|insets| self.inside(insets));
        self.host.set_areas(&mut self.tree, area, beside);
    }

    pub fn set_popup_uncontained(
        &mut self,
        overlay: OverlayId,
        uncontained: bool,
    ) -> Option<aqua_core::Rect> {
        self.host
            .set_popup_uncontained(&mut self.tree, overlay, uncontained)
    }

    pub fn set_popup_placement(
        &mut self,
        overlay: OverlayId,
        placement: aqua_ui::overlay::Placement,
    ) -> Option<aqua_core::Rect> {
        self.host
            .set_popup_placement(&mut self.tree, overlay, placement)
    }

    pub fn set_popup_pointer_anchor(
        &mut self,
        overlay: OverlayId,
        point: aqua_core::Point,
    ) -> Option<aqua_core::Rect> {
        self.host
            .set_popup_pointer_anchor(&mut self.tree, overlay, point)
    }

    pub fn open_popup(
        &mut self,
        owner: NodeId,
        content: Element,
        options: PopupOptions,
    ) -> Result<OverlayId, PopupError> {
        self.open_bound_popup(owner, content, options, None, false)
    }

    pub fn open_popup_measured(
        &mut self,
        owner: NodeId,
        content: Element,
        options: PopupOptions,
    ) -> Result<OverlayId, PopupError> {
        self.open_bound_popup(owner, content, options, None, true)
    }

    fn open_bound_popup(
        &mut self,
        owner: NodeId,
        content: Element,
        options: PopupOptions,
        control_owner: Option<NodeId>,
        measure_content: bool,
    ) -> Result<OverlayId, PopupError> {
        if self.disposed {
            return Err(PopupError::Disposed);
        }
        let content = match options.kind {
            aqua_ui::overlay::OverlayKind::Menu if control_owner.is_some() => content,
            aqua_ui::overlay::OverlayKind::Menu => {
                content.popup_defaults(options.kind).role(Role::Menu)
            }
            aqua_ui::overlay::OverlayKind::Dialog => {
                content.popup_defaults(options.kind).role(Role::Dialog)
            }
            aqua_ui::overlay::OverlayKind::Tooltip => {
                content.popup_defaults(options.kind).role(Role::Tooltip)
            }
            aqua_ui::overlay::OverlayKind::Popover => content.popup_defaults(options.kind),
        };
        let mut specs =
            lower_specs(&content).map_err(|error| PopupError::Content(error.to_string()))?;
        if specs.len() != 1 {
            return Err(PopupError::Content(
                "popup content must have one root".to_owned(),
            ));
        }
        let mut spec = specs.pop().unwrap();
        if let Some(owner) = control_owner {
            spec.control = Some(Box::new(Control::SelectPopup(owner)));
        }
        let parent = self.overlay_for_node(owner);
        let request = PopupRequest {
            owner,
            parent,
            kind: options.kind,
            modality: options.modality,
            dismiss: options.dismiss,
            content: spec,
            placement: options.placement,
            autofocus: None,
            focus_root: options.focus != PopupFocus::Preserve,
        };
        let overlay = if measure_content {
            let measurer = aqua_ui::layout::ProfiledMeasurer {
                fonts: self.fonts.clone(),
                scale: self.scale,
                rounded_line_height: self.color_profile == aqua_core::ColorProfile::EncodedSrgb,
                pixel_wrap: self.color_profile == aqua_core::ColorProfile::EncodedSrgb,
            };
            self.host
                .open_popup_measured(&mut self.tree, request, options.at, &measurer)
        } else {
            self.host.open_popup_at(&mut self.tree, request, options.at)
        }
        .map_err(PopupError::Host)?;
        let root = self.host.popup_root(overlay).unwrap();
        let mut view = View::new(self.runtime.create_scope(), self.tree.command_sink());
        if let Err(error) = view.bind_existing(&mut self.tree, root, content) {
            self.host
                .close_popup(&mut self.tree, overlay, CloseReason::Requested);
            view.dispose();
            return Err(PopupError::Content(error.to_string()));
        }
        if options.kind == aqua_ui::overlay::OverlayKind::Tooltip {
            self.tree.listen_input(
                root,
                aqua_ui::input::InputKind::PointerEnter,
                aqua_ui::input::EventPhase::Bubble,
                Rc::new(move |_| aqua_ui::input::InputResponse {
                    commands: vec![UiCommand::TooltipPortalEnter { node: owner }],
                    ..Default::default()
                }),
            );
            self.tree.listen_input(
                root,
                aqua_ui::input::InputKind::PointerLeave,
                aqua_ui::input::EventPhase::Bubble,
                Rc::new(move |_| aqua_ui::input::InputResponse {
                    commands: vec![UiCommand::TooltipPortalLeave { node: owner }],
                    ..Default::default()
                }),
            );
        }
        if options.focus == PopupFocus::First {
            let mut stack = self
                .tree
                .get(root)
                .unwrap()
                .children
                .iter()
                .rev()
                .copied()
                .collect::<Vec<_>>();
            while let Some(node) = stack.pop() {
                let Some(record) = self.tree.get(node) else {
                    continue;
                };
                if record.focusable && record.tab_index >= 0 && !self.tree.is_disabled(node) {
                    self.tree.set_focused(Some(node));
                    break;
                }
                stack.extend(record.children.iter().rev().copied());
            }
        }
        if let Some(enter) = options.presence.enter_motion() {
            let kind = self.motion.runtime.theme().resolve(enter).kind();
            self.animate_popup(
                overlay,
                aqua_ui::overlay_host::PopupMotion {
                    property: aqua_motion::Property::Opacity,
                    from: aqua_motion::MotionValue::Scalar(0.0),
                    to: aqua_motion::MotionValue::Scalar(1.0),
                    kind,
                },
            );
            if let Some((dx, dy)) = options.presence.slide_offset() {
                self.animate_popup(
                    overlay,
                    aqua_ui::overlay_host::PopupMotion {
                        property: aqua_motion::Property::Translate,
                        from: aqua_motion::MotionValue::Pair(dx, dy),
                        to: aqua_motion::MotionValue::Pair(0.0, 0.0),
                        kind,
                    },
                );
            }
        }
        if let Some(exit) = options.presence.exit_motion() {
            let kind = self.motion.runtime.theme().resolve(exit).kind();
            self.host.set_popup_exit(
                overlay,
                aqua_ui::overlay_host::PopupExit {
                    kind,
                    slide: options.presence.slide_offset(),
                },
            );
        }
        let pending = Rc::new(RefCell::new(None));
        if let Some(reactive) = options.reactive {
            reactive.attach(view.scope(), pending.clone());
        }
        self.overlays.bound_popups.insert(
            overlay,
            BoundPopup {
                view,
                owner: control_owner,
                kind: options.kind,
                on_close: options.on_close,
                pending,
            },
        );
        Ok(overlay)
    }

    pub fn refresh_popup(
        &mut self,
        overlay: OverlayId,
        content: Element,
    ) -> Result<(), PopupError> {
        if self.disposed {
            return Err(PopupError::Disposed);
        }
        let Some(popup) = self.overlays.bound_popups.get_mut(&overlay) else {
            return Err(PopupError::Content("popup is closed".to_owned()));
        };
        let specs =
            lower_specs(&content).map_err(|error| PopupError::Content(error.to_string()))?;
        let root = popup
            .view
            .root()
            .ok_or_else(|| PopupError::Content("popup root is absent".to_owned()))?;
        if specs.len() != 1
            || self.tree.get(root).is_none_or(|record| {
                std::mem::discriminant(&record.kind) != std::mem::discriminant(&specs[0].kind)
            })
        {
            return Err(PopupError::Content(
                "popup refresh must preserve its root kind".to_owned(),
            ));
        }
        let content = content
            .popup_defaults(popup.kind)
            .role(self.tree.get(root).unwrap().semantics.role);
        popup
            .view
            .set_content(&mut self.tree, vec![content])
            .map_err(|error| PopupError::Content(error.to_string()))?;
        self.tree.drain_commands();
        self.host.reanchor_popup(&mut self.tree, overlay);
        Ok(())
    }

    pub(super) fn refresh_reactive_popups(&mut self) -> Result<(), String> {
        let updates: Vec<_> = self
            .overlays
            .bound_popups
            .iter()
            .filter_map(|(overlay, popup)| {
                popup
                    .pending
                    .borrow_mut()
                    .take()
                    .map(|content| (*overlay, content))
            })
            .collect();
        for (overlay, content) in updates {
            self.refresh_popup(overlay, content)
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    pub fn close_popup(&mut self, overlay: OverlayId) -> bool {
        let closed = self
            .host
            .close_popup(&mut self.tree, overlay, CloseReason::Requested);
        self.sync_bound_popups();
        !closed.is_empty()
    }

    pub(super) fn overlay_for_node(&self, mut node: NodeId) -> Option<OverlayId> {
        loop {
            if let Some(overlay) = self.host.overlay_of_root(node) {
                return Some(overlay);
            }
            node = self.tree.get(node)?.parent?;
        }
    }

    pub(super) fn sync_bound_popups(&mut self) {
        self.host.sync_lifecycle(&mut self.tree);
        for closed in self.host.take_closed() {
            if let Some(popup) = self.overlays.bound_popups.remove(&closed.id) {
                popup.view.dispose();
                match self.overlays.tooltip {
                    TooltipState::Open {
                        owner,
                        overlay,
                        root,
                        ..
                    }
                    | TooltipState::Closing {
                        owner,
                        overlay,
                        root,
                        ..
                    } if overlay == closed.id => {
                        self.tree.remove_described_by(owner, root);
                        self.overlays.tooltip = TooltipState::Idle;
                    }
                    _ => {}
                }
                if let Some(owner) = popup.owner {
                    self.overlays.select_popups.remove(&owner);
                    self.tree.close_control_select(owner);
                }
                if let Some(callback) = popup.on_close {
                    callback(closed.reason);
                }
            }
        }
    }

    pub(super) fn process_control_requests(&mut self) {
        self.tree.drain_commands();
        self.sync_bound_popups();
        for request in self.tree.take_control_requests() {
            match request {
                ControlRequest::OpenPopup {
                    owner,
                    content,
                    options,
                } => {
                    if self.host.input_allowed(&self.tree, owner)
                        && !self.tree.is_disabled(owner)
                        && let Err(error) = self.open_popup(owner, *content, options)
                    {
                        self.frame.last_build_error = Some(error.to_string());
                    }
                }
                ControlRequest::ArmTooltip {
                    owner,
                    tooltip,
                    trigger,
                } => match &mut self.overlays.tooltip {
                    TooltipState::Armed {
                        owner: current,
                        source,
                        ..
                    }
                    | TooltipState::Open {
                        owner: current,
                        source,
                        ..
                    } if *current == owner => source.set(trigger, true),
                    TooltipState::Closing {
                        owner: current,
                        overlay,
                        root,
                        source,
                        ..
                    } if *current == owner => {
                        source.set(trigger, true);
                        self.overlays.tooltip = TooltipState::Open {
                            owner,
                            overlay: *overlay,
                            root: *root,
                            source: *source,
                        };
                    }
                    _ => {
                        self.dismiss_tooltip();
                        let delay = if tooltip.delay.is_finite() {
                            tooltip.delay.max(0.0)
                        } else {
                            0.5
                        };
                        let mut source = TooltipSources::default();
                        source.set(trigger, true);
                        self.overlays.tooltip = TooltipState::Armed {
                            owner,
                            show_at: self.clock + delay,
                            tooltip,
                            source,
                        };
                    }
                },
                ControlRequest::HideTooltip { owner, trigger } => {
                    match &mut self.overlays.tooltip {
                        TooltipState::Armed {
                            owner: current,
                            source,
                            ..
                        }
                        | TooltipState::Open {
                            owner: current,
                            source,
                            ..
                        } if *current == owner => {
                            source.set(trigger, false);
                            if !source.active() {
                                self.finish_tooltip_trigger(trigger);
                            }
                        }
                        _ => {}
                    }
                }
                ControlRequest::TooltipPortalEnter { owner } => match &mut self.overlays.tooltip {
                    TooltipState::Closing {
                        owner: current,
                        overlay,
                        root,
                        source,
                        ..
                    }
                    | TooltipState::Open {
                        owner: current,
                        overlay,
                        root,
                        source,
                    } if *current == owner => {
                        source.portal = true;
                        self.overlays.tooltip = TooltipState::Open {
                            owner,
                            overlay: *overlay,
                            root: *root,
                            source: *source,
                        };
                    }
                    _ => {}
                },
                ControlRequest::TooltipPortalLeave { owner } => {
                    if let TooltipState::Open {
                        owner: current,
                        source,
                        ..
                    } = &mut self.overlays.tooltip
                        && *current == owner
                    {
                        source.portal = false;
                        if !source.active() {
                            self.finish_tooltip_trigger(TooltipTrigger::Pointer);
                        }
                    }
                }
                ControlRequest::OpenSelect { owner } => {
                    if self.overlays.select_popups.contains_key(&owner) {
                        continue;
                    }
                    let Some(select) = self.tree.select_options(owner) else {
                        continue;
                    };
                    let options = select.options.clone();
                    let highlighted = select.highlighted();
                    let sink = self.tree.command_sink();
                    let width = self
                        .tree
                        .rect(owner)
                        .map_or(240.0, |rect| rect.w.max(144.0));
                    let height =
                        (options.len() as f32 * 32.0 + 8.0).min((self.viewport.h - 16.0).max(32.0));
                    let surface = self
                        .tree
                        .get(owner)
                        .and_then(|record| record.paint().fill)
                        .filter(|fill| fill.alpha >= 1.0);
                    let background = surface.unwrap_or_else(|| self.tree.control_theme().popover());
                    let inherited_foreground = self
                        .tree
                        .get(owner)
                        .and_then(|record| record.children.first())
                        .and_then(|node| self.tree.get(*node))
                        .and_then(|record| match &record.kind {
                            aqua_ui::tree::NodeKind::Text(text) => Some(text.color),
                            _ => None,
                        })
                        .unwrap_or(aqua_core::Oklch::WHITE);
                    let foreground = accessible_select_foreground(inherited_foreground, background);
                    let use_defaults =
                        surface.is_none() && foreground == self.tree.control_theme().foreground();
                    let items = options
                        .iter()
                        .enumerate()
                        .map(|(index, option)| {
                            let sink = sink.clone();
                            let mut label = ui::Text::new(option.label.clone());
                            let mut row = Style::new();
                            if !use_defaults {
                                label = label.color(foreground);
                                row = row
                                    .background(aqua_core::Oklch::TRANSPARENT)
                                    .focus_ring(1.5, foreground);
                            }
                            ui::Button::builder()
                                .style(row)
                                .style(
                                    Style::new()
                                        .width(px(width - 8.0))
                                        .height(px(32.0))
                                        .justify(aqua_ui::style::Justify::Start.into())
                                        .radius(px(6.0))
                                        .padding(px(6.0))
                                        .flex_shrink(0.0),
                                )
                                .on_activate(move || {
                                    sink.push(UiCommand::ChooseOption { node: owner, index })
                                })
                                .child(label.build())
                                .build()
                                .select_option()
                                .disabled(option.disabled)
                                .aria_label(option.label.clone())
                        })
                        .collect::<Vec<_>>();
                    let panel = match surface {
                        Some(color) => Style::new()
                            .background(color)
                            .border_of(1.0, self.tree.control_theme().border()),
                        None => Style::new(),
                    };
                    let content = ui::Scroll::new()
                        .style(panel)
                        .style(
                            Style::new()
                                .width(px(width))
                                .height(px(height))
                                .radius(px(8.0))
                                .padding(px(4.0))
                                .axis(Axis::Column),
                        )
                        .children(items)
                        .build()
                        .popup_defaults(aqua_ui::overlay::OverlayKind::Menu)
                        .role(Role::ListBox)
                        .generated_for(&self.tree, owner);
                    match self.open_bound_popup(
                        owner,
                        content,
                        PopupOptions::menu(),
                        Some(owner),
                        false,
                    ) {
                        Ok(overlay) => {
                            self.overlays.select_popups.insert(owner, overlay);
                            if let Some(index) = highlighted {
                                self.highlight_select(owner, index);
                            }
                        }
                        Err(error) => {
                            self.frame.last_build_error = Some(error.to_string());
                            self.tree.close_control_select(owner);
                        }
                    }
                }
                ControlRequest::CloseSelect { owner } => {
                    if let Some(overlay) = self.overlays.select_popups.get(&owner).copied() {
                        self.close_popup(overlay);
                    }
                }
                ControlRequest::HighlightSelect { owner, index } => {
                    self.highlight_select(owner, index)
                }
                ControlRequest::FocusCollectionRow(focus) => self.focus_collection_row(focus),
                ControlRequest::CloseSubmenu { item } => self.close_submenu(item),
            }
        }
        self.advance_tooltip();
    }

    pub(super) fn dismiss_tooltip(&mut self) {
        match std::mem::take(&mut self.overlays.tooltip) {
            TooltipState::Idle | TooltipState::Armed { .. } => {}
            TooltipState::Open {
                owner,
                overlay,
                root,
                ..
            }
            | TooltipState::Closing {
                owner,
                overlay,
                root,
                ..
            } => {
                self.tree.remove_described_by(owner, root);
                self.close_popup(overlay);
            }
        }
    }

    pub(super) fn cancel_armed_tooltip(&mut self) {
        if matches!(self.overlays.tooltip, TooltipState::Armed { .. }) {
            self.overlays.tooltip = TooltipState::Idle;
        }
    }

    fn finish_tooltip_trigger(&mut self, trigger: TooltipTrigger) {
        if trigger == TooltipTrigger::Pointer
            && let TooltipState::Open {
                owner,
                overlay,
                root,
                source,
            } = self.overlays.tooltip
        {
            self.overlays.tooltip = TooltipState::Closing {
                owner,
                overlay,
                root,
                source,
                close_at: self.clock + TOOLTIP_CLOSE_GRACE,
            };
        } else {
            self.dismiss_tooltip();
        }
    }

    fn advance_tooltip(&mut self) {
        match &self.overlays.tooltip {
            TooltipState::Armed { show_at, .. } if *show_at <= self.clock => {
                let TooltipState::Armed {
                    owner,
                    tooltip,
                    source,
                    ..
                } = std::mem::take(&mut self.overlays.tooltip)
                else {
                    unreachable!()
                };
                if self.tree.get(owner).is_some()
                    && !self.tree.is_disabled(owner)
                    && self.host.input_allowed(&self.tree, owner)
                {
                    let pointer = (source.pointer && !source.focus && tooltip.pointer_anchored)
                        .then(|| self.tree.pointer_position())
                        .flatten();
                    let result = if let Some(pointer) = pointer {
                        self.open_popup_measured(
                            owner,
                            (tooltip.content)(),
                            PopupOptions::tooltip()
                                .presence(tooltip.presence)
                                .at(pointer),
                        )
                    } else {
                        self.open_popup_measured(
                            owner,
                            (tooltip.content)(),
                            PopupOptions::tooltip().presence(tooltip.presence),
                        )
                    };
                    match result {
                        Ok(overlay) => {
                            if pointer.is_some() {
                                self.host.set_pointer_tooltip(&mut self.tree, overlay);
                            }
                            if let Some(root) = self.host.popup_root(overlay) {
                                self.tree.add_described_by(owner, root);
                                self.overlays.tooltip = TooltipState::Open {
                                    owner,
                                    overlay,
                                    root,
                                    source,
                                };
                            }
                        }
                        Err(error) => self.frame.last_build_error = Some(error.to_string()),
                    }
                }
            }
            TooltipState::Closing { close_at, .. } if *close_at <= self.clock => {
                self.dismiss_tooltip();
            }
            _ => {}
        }
    }

    pub(super) fn tooltip_deadline(&self) -> Option<f64> {
        match &self.overlays.tooltip {
            TooltipState::Armed { show_at, .. } => Some(*show_at),
            TooltipState::Closing { close_at, .. } => Some(*close_at),
            TooltipState::Idle | TooltipState::Open { .. } => None,
        }
    }

    fn highlight_select(&mut self, owner: NodeId, index: usize) {
        let Some(root) = self
            .overlays
            .select_popups
            .get(&owner)
            .and_then(|overlay| self.host.popup_root(*overlay))
        else {
            return;
        };
        let Some(children) = self.tree.get(root).map(|record| record.children.clone()) else {
            return;
        };
        for (position, child) in children.iter().copied().enumerate() {
            if let Some(record) = self.tree.get(child) {
                let mut semantics = record.semantics.clone();
                let active = position == index;
                semantics.selected = active;
                semantics.active_descendant = active;
                self.tree.set_semantics(child, semantics);
            }
        }
        if let Some(child) = children.get(index).copied() {
            self.tree.set_focused(Some(child));
            if let (Some(row), Some(viewport)) = (self.tree.rect(child), self.tree.rect(root)) {
                let mut offset = self.tree.scroll_offset(root).unwrap_or(Point::ZERO);
                let top = row.y - viewport.y;
                if top < offset.y {
                    offset.y = top;
                }
                if top + row.h > offset.y + viewport.h {
                    offset.y = top + row.h - viewport.h;
                }
                self.tree.scroll_to(root, offset);
            }
        }
    }
}

fn relative_luminance(color: aqua_core::Oklch) -> f32 {
    let [r, g, b, _] = color.to_srgb8();
    let [rl, gl, bl] = aqua_core::color::srgb8_to_linear([r, g, b]);
    0.2126 * rl + 0.7152 * gl + 0.0722 * bl
}

fn contrast_ratio(a: aqua_core::Oklch, b: aqua_core::Oklch) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (lighter, darker) = if la >= lb { (la, lb) } else { (lb, la) };
    (lighter + 0.05) / (darker + 0.05)
}

fn accessible_select_foreground(
    foreground: aqua_core::Oklch,
    background: aqua_core::Oklch,
) -> aqua_core::Oklch {
    if foreground.alpha >= 1.0 && contrast_ratio(foreground, background) >= 4.5 {
        foreground
    } else if contrast_ratio(aqua_core::Oklch::BLACK, background)
        >= contrast_ratio(aqua_core::Oklch::WHITE, background)
    {
        aqua_core::Oklch::BLACK
    } else {
        aqua_core::Oklch::WHITE
    }
}
