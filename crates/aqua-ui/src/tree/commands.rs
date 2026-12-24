use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use aqua_core::{NodeId, Point, PointerButton, PointerEvent, RawId};
use aqua_text::StyledSpan;

use super::{interaction, NodeKind, NodeSpec, TextInlineGlyph, TextInlinePaint, UiTree};
use crate::style::LayoutStyle;

/// Action a node can raise (button activation, text commit, ...). Registration
/// lives in the tree; dispatch lives in `events.rs`; handling lives in the
/// host (facade/reactive), which routes back through [`UiCommand`]s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionKind {
    Custom(u64),
    /// Activation gesture (click/tap/Enter on an activatable node).
    Activate,
    AccessibilityActivate,
    /// Editable text content changed (carries the new committed text).
    TextChanged,
    /// Keyboard focus entered or left the node.
    FocusChanged,
    /// Enter in a single-line editable field.
    Submit,
    AccessibilityRequest,
    ShowContextMenu,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AccessibilityRequest {
    SetValue(f64),
    Increment,
    Decrement,
    ShowContextMenu,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ActivationSource {
    Pointer {
        down: aqua_core::PointerEvent,
        up: aqua_core::PointerEvent,
        button: aqua_core::PointerButton,
        modifiers: aqua_core::Modifiers,
        click_count: Option<usize>,
    },
    Keyboard(aqua_core::KeyEvent),
    Touch {
        position: Point,
        tap_count: usize,
        long_press: bool,
    },
}

#[derive(Debug, Clone)]
pub struct ActionEvent {
    pub source: Option<ActivationSource>,
    /// Source node.
    pub node: NodeId,
    /// What happened.
    pub kind: ActionKind,
    /// New committed text for [`ActionKind::TextChanged`].
    pub text: Option<String>,
    /// Focused state for [`ActionKind::FocusChanged`].
    pub focused: Option<bool>,
    pub request: Option<AccessibilityRequest>,
}

/// Action callback: event data in, host notification out (channels/signals).
/// Must not block; must not touch the tree (it has no handle to it).
pub type ActionCallback = Box<dyn Fn(ActionEvent)>;

/// Targeted UI update enqueued by bindings/effects and drained before layout.
/// Commands apply in enqueue order; a command naming a removed node is
/// dropped (never panics, never resurrects).
#[derive(Debug)]
pub enum UiCommand {
    RefreshRegion {
        node: NodeId,
        cause: aqua_reactive::BindingCause,
    },
    Property(crate::program::PropertyUpdate),
    Fills(crate::paint::FillUpdate),
    Interaction(Box<interaction::InteractionCommand>),
    EditText {
        node: NodeId,
        revision: Option<u64>,
        edit: crate::input::TextEdit,
    },
    OpenPopup {
        node: NodeId,
        content: Box<crate::element::Element>,
        options: crate::popup::PopupOptions,
    },
    ArmTooltip {
        node: NodeId,
        tooltip: crate::popup::Tooltip,
        trigger: crate::popup::TooltipTrigger,
    },
    HideTooltip {
        node: NodeId,
        trigger: crate::popup::TooltipTrigger,
    },
    TooltipPortalEnter {
        node: NodeId,
    },
    TooltipPortalLeave {
        node: NodeId,
    },
    ChooseOption {
        node: NodeId,
        index: usize,
    },
    SetControlValue {
        node: NodeId,
        value: f64,
    },
    StepControlValue {
        node: NodeId,
        delta: f64,
    },
    FollowTextCaret {
        node: NodeId,
    },
    SetTextPresentation {
        node: NodeId,
        spans: Vec<StyledSpan>,
        glyphs: Vec<TextInlineGlyph>,
    },
    SetTextInlinePaint {
        node: NodeId,
        paints: Vec<TextInlinePaint>,
    },
    /// Replace text content (editor state preserved).
    SetText {
        /// Target node.
        node: NodeId,
        /// New content.
        text: String,
    },
    /// Replace style (layout-invalidating).
    SetStyle {
        /// Target node.
        node: NodeId,
        /// New style.
        style: LayoutStyle,
    },
    /// Scroll to an offset (clamped to content).
    SetScroll {
        /// Target scroll node.
        node: NodeId,
        /// Desired offset.
        offset: Point,
    },
    /// Move keyboard focus (`None` = blur).
    RequestFocus {
        /// Target node.
        node: Option<NodeId>,
    },
    /// Insert a descriptor subtree under `parent` at `index`. Boxed to
    /// keep queued commands small (descriptors own child subtrees).
    Insert {
        /// Parent node.
        parent: NodeId,
        /// Child position.
        index: usize,
        /// Subtree to mount.
        spec: Box<NodeSpec>,
    },
    /// Remove a node and its subtree.
    Remove {
        /// Target node.
        node: NodeId,
    },
    /// Reorder a child within its parent.
    Move {
        /// Parent node.
        parent: NodeId,
        /// Child to move.
        child: NodeId,
        /// New position.
        index: usize,
    },
}

#[derive(Debug)]
enum QueuedCommand {
    Interaction(Box<interaction::InteractionCommand>),
    Property(crate::program::PropertyUpdate),
    Other(Box<UiCommand>),
}

impl QueuedCommand {
    fn into_command(self) -> UiCommand {
        match self {
            Self::Interaction(command) => UiCommand::Interaction(command),
            Self::Property(update) => UiCommand::Property(update),
            Self::Other(command) => *command,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct CommandSink {
    queue: Rc<RefCell<Vec<QueuedCommand>>>,
    pub(super) invalidation_counter: Rc<std::cell::Cell<u64>>,
}

impl CommandSink {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn invalidation_counter(&self) -> Rc<std::cell::Cell<u64>> {
        self.invalidation_counter.clone()
    }

    pub fn push(&self, cmd: UiCommand) {
        self.queue.borrow_mut().push(match cmd {
            UiCommand::Interaction(command) => QueuedCommand::Interaction(command),
            UiCommand::Property(update) => QueuedCommand::Property(update),
            other => QueuedCommand::Other(Box::new(other)),
        });
    }

    fn take_batch(&self) -> Vec<QueuedCommand> {
        std::mem::take(&mut *self.queue.borrow_mut())
    }

    #[must_use]
    pub fn take(&self) -> Vec<UiCommand> {
        self.take_batch()
            .into_iter()
            .map(QueuedCommand::into_command)
            .collect()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.queue.borrow().len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.queue.borrow().is_empty()
    }
}

#[derive(Default)]
pub(crate) struct CommandState {
    pub(super) sink: CommandSink,
    pub(super) actions: HashMap<RawId, Vec<(ActionKind, ActionCallback)>>,
    pub(super) bound_actions: HashMap<RawId, Vec<ActionKind>>,
    pub(super) press_captures: HashMap<u64, NodeId>,
    pub(crate) press_sources: HashMap<u64, (PointerEvent, PointerButton)>,
}

impl UiTree {
    /// Move keyboard focus (validates liveness + focusability). Fires
    /// [`ActionKind::FocusChanged`] on both ends when the focus changes.
    pub fn cancel_blocked_presses(&mut self, allowed: impl Fn(&Self, NodeId) -> bool) {
        let blocked: Vec<_> = self
            .commands
            .press_captures
            .iter()
            .filter(|(_, node)| {
                self.get(**node).is_none() || self.is_disabled(**node) || !allowed(self, **node)
            })
            .map(|(contact, _)| *contact)
            .collect();
        for contact in blocked {
            self.commands.press_sources.remove(&contact);
            self.take_press(contact);
        }
    }

    /// Register an action callback for `(node, kind)` (replaces any prior).
    /// Returned ids from mount/sync stay stable across keyed updates, so one
    /// registration survives reorder; removal drops callbacks with the node.
    pub fn set_action_callback(
        &mut self,
        node: NodeId,
        kind: ActionKind,
        cb: ActionCallback,
    ) -> bool {
        if !self.nodes.contains(node.raw()) {
            return false;
        }
        if let Some(bound) = self.commands.bound_actions.get_mut(&node.raw()) {
            bound.retain(|existing| *existing != kind);
            if bound.is_empty() {
                self.commands.bound_actions.remove(&node.raw());
            }
        }
        let entries = self.commands.actions.entry(node.raw()).or_default();
        if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| *k == kind) {
            *existing = cb;
        } else {
            entries.push((kind, cb));
        }
        true
    }

    pub(crate) fn set_bound_action_callback(
        &mut self,
        node: NodeId,
        kind: ActionKind,
        callback: ActionCallback,
    ) {
        if self.set_action_callback(node, kind, callback) {
            self.invalidate_bindings(node);
            let bound = self.commands.bound_actions.entry(node.raw()).or_default();
            if !bound.contains(&kind) {
                bound.push(kind);
            }
        }
    }

    pub(crate) fn retain_bound_actions(&mut self, node: NodeId, kinds: &[ActionKind]) {
        let Some(bound) = self.commands.bound_actions.get_mut(&node.raw()) else {
            return;
        };
        let mut stale: Vec<ActionKind> = Vec::new();
        bound.retain(|kind| {
            if kinds.contains(kind) {
                true
            } else {
                stale.push(*kind);
                false
            }
        });
        if bound.is_empty() {
            self.commands.bound_actions.remove(&node.raw());
        }
        if !stale.is_empty()
            && let Some(entries) = self.commands.actions.get_mut(&node.raw())
        {
            entries.retain(|(kind, _)| !stale.contains(kind));
            if entries.is_empty() {
                self.commands.actions.remove(&node.raw());
            }
        }
    }

    /// Fire an action: invoke the registered callback with event data only.
    /// Callbacks run during dispatch and cannot reenter the tree; hosts route
    /// follow-up mutations back through [`UiTree::push_command`].
    pub fn fire_action(&self, event: ActionEvent) {
        if let Some(entries) = self.commands.actions.get(&event.node.raw())
            && let Some((_, cb)) = entries.iter().find(|(kind, _)| *kind == event.kind)
        {
            cb(event);
        }
    }

    /// Whether `(node, kind)` has a registered callback.
    #[must_use]
    pub fn has_action(&self, node: NodeId, kind: ActionKind) -> bool {
        self.commands
            .actions
            .get(&node.raw())
            .is_some_and(|entries| entries.iter().any(|(k, _)| *k == kind))
    }

    /// Arm a press capture: `contact` will activate `node` if released
    /// inside its bounds. Replaces any previous arm for the contact.
    pub fn arm_press(&mut self, contact: u64, node: NodeId) {
        if let Some(previous) = self.commands.press_captures.insert(contact, node) {
            self.queue_interaction_event(previous, interaction::InteractionEvent::Press(false));
        }
        self.queue_interaction_event(node, interaction::InteractionEvent::Press(true));
    }

    /// Consume and return the armed node for `contact`, if any.
    pub fn take_press(&mut self, contact: u64) -> Option<NodeId> {
        let node = self.commands.press_captures.remove(&contact);
        if let Some(node) = node {
            self.queue_interaction_event(node, interaction::InteractionEvent::Press(false));
        }
        node
    }

    /// Clear all armed presses (window focus loss).
    pub fn clear_presses(&mut self) {
        for node in self
            .commands
            .press_captures
            .values()
            .copied()
            .collect::<Vec<_>>()
        {
            self.queue_interaction_event(node, interaction::InteractionEvent::Press(false));
        }
        self.commands.press_captures.clear();
        self.commands.press_sources.clear();
        self.semantics.pending_keyboard_activation = None;
    }

    /// Enqueue a binding command; applied at the next layout boundary.
    /// Safe to call during event dispatch: commands queue, they never apply
    /// reentrantly.
    pub fn push_command(&mut self, cmd: UiCommand) {
        self.commands.sink.push(cmd);
    }

    /// Cloneable queue handle for reactive effects and host bindings.
    /// Captured callbacks push [`UiCommand`]s here; the tree drains them via
    /// [`UiTree::drain_commands`] before layout. No tree reference is
    /// captured, so effects cannot reenter the tree during dispatch.
    #[must_use]
    pub fn command_sink(&self) -> CommandSink {
        self.commands.sink.clone()
    }

    /// Pending command count (diagnostics: bindings must not grow this
    /// without bound between frames).
    #[must_use]
    pub fn pending_commands(&self) -> usize {
        self.commands.sink.len()
    }

    pub fn drain_commands(&mut self) -> usize {
        let mut queue = self.commands.sink.take_batch();
        let mut count = 0;
        while !queue.is_empty() {
            count += queue.len();
            for cmd in queue {
                match cmd.into_command() {
                    UiCommand::RefreshRegion { node, cause } => {
                        let _cause = self.dirty.update_log.enter(cause);
                        if let Some(mut region) = self.layout.regions.remove(&node) {
                            if let Err(error) = region.update(self) {
                                self.layout.region_errors.push(error);
                            }
                            if self.get(node).is_some() {
                                if region.needs_layout() {
                                    self.layout.region_layouts.insert(node);
                                    self.layout.pending_region_layouts.insert(node);
                                } else {
                                    self.layout.region_layouts.remove(&node);
                                }
                                self.layout.regions.insert(node, region);
                            }
                        }
                    }
                    UiCommand::Property(update) => crate::program::apply(self, update),
                    UiCommand::Fills(update) => update.apply(self),
                    UiCommand::Interaction(command) => self.apply_interaction_command(*command),
                    UiCommand::EditText {
                        node,
                        revision,
                        edit,
                    } => {
                        self.apply_text_edit(node, revision, edit);
                    }
                    UiCommand::OpenPopup {
                        node,
                        content,
                        options,
                    } => self
                        .control_router
                        .request(crate::controls::ControlRequest::OpenPopup {
                            owner: node,
                            content,
                            options,
                        }),
                    UiCommand::ArmTooltip {
                        node,
                        tooltip,
                        trigger,
                    } => self
                        .control_router
                        .request(crate::controls::ControlRequest::ArmTooltip {
                            owner: node,
                            tooltip,
                            trigger,
                        }),
                    UiCommand::HideTooltip { node, trigger } => {
                        self.control_router
                            .request(crate::controls::ControlRequest::HideTooltip {
                                owner: node,
                                trigger,
                            })
                    }
                    UiCommand::TooltipPortalEnter { node } => self.control_router.request(
                        crate::controls::ControlRequest::TooltipPortalEnter { owner: node },
                    ),
                    UiCommand::TooltipPortalLeave { node } => self.control_router.request(
                        crate::controls::ControlRequest::TooltipPortalLeave { owner: node },
                    ),
                    UiCommand::ChooseOption { node, index } => {
                        self.choose_control_option(node, index);
                    }
                    UiCommand::SetControlValue { node, value } => {
                        self.set_control_value(node, value);
                    }
                    UiCommand::StepControlValue { node, delta } => {
                        self.step_control_value(node, delta);
                    }
                    UiCommand::FollowTextCaret { node } => {
                        if let Some(record) = self.get_mut(node)
                            && let NodeKind::Text(text) = &mut record.kind
                            && text.external_text_input
                        {
                            text.follow_text_caret = true;
                            self.text.follow_caret_queue.push(node);
                        }
                    }
                    UiCommand::SetTextPresentation {
                        node,
                        spans,
                        glyphs,
                    } => {
                        self.edit_text(node, |text| {
                            if text.external_text_input {
                                text.spans = spans;
                                text.inline_glyphs = glyphs;
                            }
                        });
                    }
                    UiCommand::SetTextInlinePaint { node, paints } => {
                        self.edit_text(node, |text| {
                            if text.external_text_input {
                                text.inline_paints = paints;
                            }
                        });
                    }
                    UiCommand::SetText { node, text } => {
                        self.set_text(node, text);
                    }
                    UiCommand::SetStyle { node, style } => {
                        self.set_style(node, style);
                    }
                    UiCommand::SetScroll { node, offset } => {
                        self.scroll_to(node, offset);
                    }
                    UiCommand::RequestFocus { node } => {
                        self.set_focused(node);
                    }
                    UiCommand::Insert {
                        parent,
                        index,
                        spec,
                    } => {
                        self.insert_spec(parent, index, *spec);
                    }
                    UiCommand::Remove { node } => {
                        self.remove(node);
                    }
                    UiCommand::Move {
                        parent,
                        child,
                        index,
                    } => {
                        self.move_child(parent, child, index);
                    }
                }
            }
            queue = self.commands.sink.take_batch();
        }
        count
    }
}
