use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use aqua_core::{CollectionSemantics, NodeId, Role, SemanticNode};

use super::{ActionEvent, ActionKind, NodeKind, UiCommand, UiTree};

/// Accessibility metadata for one node. Roles are assigned explicitly via
/// [`UiTree::set_semantics`]: the default is `Group`, which is correct for
/// plain containers and WRONG for activatable controls — a button left as
/// `Group` is a contract violation (setting a role alone never implements
/// behavior, but a wrong role actively misinforms assistive tech).
#[derive(Debug, Clone, PartialEq)]
pub struct NodeSemantics {
    /// Accessibility role.
    pub role: Role,
    /// Human-readable label (empty label on a `Text` node falls back to its
    /// content at emission).
    pub label: String,
    /// Visible but non-interactive (skipped by focus traversal, announced).
    pub disabled: bool,
    /// Selected state (lists, tabs).
    pub selected: bool,
    /// Value text (sliders, numeric fields, checkboxes).
    pub value_text: Option<String>,
    /// Total collection size and logical positions for virtualized content
    /// (lists report `set_size`/`position_in_set`; tables report row/column
    /// counts and indices). `None` for non-collection nodes.
    pub collection: Option<Box<CollectionSemantics>>,
    pub numeric_range: Option<aqua_core::NumericRangeSemantics>,
    pub live: Option<aqua_core::LiveRegion>,
    pub busy: bool,
    pub language: Option<String>,
    pub active_descendant: bool,
    pub hidden: bool,
}

impl Default for NodeSemantics {
    fn default() -> Self {
        Self {
            role: Role::Group,
            label: String::new(),
            disabled: false,
            selected: false,
            value_text: None,
            collection: None,
            numeric_range: None,
            live: None,
            busy: false,
            language: None,
            active_descendant: false,
            hidden: false,
        }
    }
}

enum AccessGate {
    Open,
    Scoped {
        scope: NodeId,
        path: std::collections::HashSet<NodeId>,
        layered: std::collections::HashSet<NodeId>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModalOrigin {
    Element,
    Host,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ModalScope {
    pub(super) node: NodeId,
    origin: ModalOrigin,
    restore: Option<NodeId>,
}

#[derive(Default)]
pub(crate) struct SemanticsState {
    pub(super) version: u64,
    pub(super) described_by: HashMap<NodeId, Vec<NodeId>>,
    pub(super) access_hidden: HashSet<NodeId>,
    pub(super) modal_scopes: Vec<ModalScope>,
    pub(super) focused: Option<NodeId>,
    pub(super) hidden_focus: Option<NodeId>,
    pub(crate) focus_generation: u64,
    pub(crate) pending_keyboard_activation: Option<(NodeId, u64)>,
    pub(super) link_focus: Option<(NodeId, usize)>,
}

fn revision_of(parts: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

impl UiTree {
    #[must_use]
    pub fn access_values_revision(&self) -> u64 {
        revision_of((
            self.scene_version(),
            self.semantics.version,
            self.semantics.focus_generation,
            self.semantics.focused,
            self.commands.sink.invalidation_counter.get(),
        ))
    }

    #[must_use]
    pub fn access_geometry_revision(&self) -> u64 {
        revision_of((self.layout.version, self.scroll_revision()))
    }

    /// Currently focused node.
    #[must_use]
    pub fn focused(&self) -> Option<NodeId> {
        self.semantics
            .focused
            .filter(|id| self.nodes.contains(id.raw()))
    }

    pub fn set_focused(&mut self, id: Option<NodeId>) -> bool {
        if id.is_some_and(|node| {
            self.get(node).is_none_or(|record| !record.focusable)
                || self.is_disabled(node)
                || self.is_access_hidden(node)
        }) {
            return false;
        }
        self.semantics.hidden_focus = None;
        let previous = self.semantics.focused;
        if previous == id {
            return true;
        }
        self.semantics.focused = id;
        if let Some(node) = id
            && let Some(composite) = crate::navigation::roving_composite(self, node)
        {
            self.roving.insert(composite, node);
        }
        self.semantics.focus_generation = self.semantics.focus_generation.wrapping_add(1);
        self.semantics.pending_keyboard_activation = None;
        self.semantics.link_focus = None;
        self.queue_interaction_focus(previous, id);
        if let Some(prev) = previous
            && self
                .get(prev)
                .is_some_and(|record| record.tooltip.is_some())
        {
            self.commands.sink.push(UiCommand::HideTooltip {
                node: prev,
                trigger: crate::popup::TooltipTrigger::Focus,
            });
        }
        if let Some(next) = id
            && let Some(tooltip) = self.get(next).and_then(|record| record.tooltip.clone())
        {
            self.commands.sink.push(UiCommand::ArmTooltip {
                node: next,
                tooltip,
                trigger: crate::popup::TooltipTrigger::Focus,
            });
        }
        for (node, focused) in [(previous, false), (id, true)] {
            if let Some(node) = node {
                self.invalidate_region_layout(node);
                if self.get(node).is_some_and(|record| {
                    record.paint().focus_ring != crate::style::FocusRing::None
                }) {
                    self.touch_paint(node);
                }
                self.fire_action(ActionEvent {
                    source: None,
                    node,
                    kind: ActionKind::FocusChanged,
                    text: None,
                    focused: Some(focused),
                    request: None,
                });
            }
        }
        true
    }

    pub(crate) fn bump_semantics_version(&mut self) {
        self.semantics.version = self.semantics.version.wrapping_add(1);
    }

    pub fn set_semantics(&mut self, id: NodeId, semantics: NodeSemantics) -> bool {
        let Some(record) = self.nodes.get_mut(id.raw()) else {
            return false;
        };
        if record.semantics == semantics {
            return false;
        }
        record.semantics = semantics;
        self.bump_semantics_version();
        self.follow_hidden_focus();
        true
    }

    fn follow_hidden_focus(&mut self) {
        if let Some(focused) = self.semantics.focused {
            if self.is_access_hidden(focused) {
                self.set_focused(None);
                self.semantics.hidden_focus = Some(focused);
            }
            return;
        }
        let Some(node) = self
            .semantics
            .hidden_focus
            .filter(|node| !self.is_access_hidden(*node))
        else {
            return;
        };
        self.semantics.hidden_focus = None;
        if !self.set_focused(Some(node)) {
            self.semantics.focused = Some(node);
            self.semantics.focus_generation = self.semantics.focus_generation.wrapping_add(1);
            self.queue_interaction_focus(None, self.semantics.focused);
        }
    }

    pub fn add_described_by(&mut self, node: NodeId, target: NodeId) -> bool {
        if !self.nodes.contains(node.raw()) || !self.nodes.contains(target.raw()) {
            return false;
        }
        let targets = self.semantics.described_by.entry(node).or_default();
        if targets.contains(&target) {
            return false;
        }
        targets.push(target);
        self.semantics.version = self.semantics.version.wrapping_add(1);
        true
    }

    pub fn remove_described_by(&mut self, node: NodeId, target: NodeId) -> bool {
        let Some(targets) = self.semantics.described_by.get_mut(&node) else {
            return false;
        };
        let before = targets.len();
        targets.retain(|existing| *existing != target);
        if targets.len() == before {
            return false;
        }
        if targets.is_empty() {
            self.semantics.described_by.remove(&node);
        }
        self.semantics.version = self.semantics.version.wrapping_add(1);
        true
    }

    pub fn set_access_hidden(&mut self, node: NodeId, hidden: bool) {
        let changed = match hidden {
            true => self.semantics.access_hidden.insert(node),
            false => self.semantics.access_hidden.remove(&node),
        };
        if changed {
            self.dirty.content_version += 1;
            self.invalidate_fill_changes();
            self.follow_hidden_focus();
        }
    }

    pub fn set_modal_scope(&mut self, node: NodeId, modal: bool) {
        self.update_modal_scope(node, ModalOrigin::Host, modal);
    }

    pub(crate) fn set_element_modal_scope(&mut self, node: NodeId, modal: bool) {
        self.update_modal_scope(node, ModalOrigin::Element, modal);
    }

    fn update_modal_scope(&mut self, node: NodeId, origin: ModalOrigin, modal: bool) {
        let present = self
            .semantics
            .modal_scopes
            .iter()
            .any(|scope| scope.node == node && scope.origin == origin);
        match (modal, present) {
            (true, false) if self.nodes.contains(node.raw()) => {
                let restore = self
                    .semantics
                    .focused
                    .filter(|focused| !self.is_within(*focused, node));
                self.semantics.modal_scopes.push(ModalScope {
                    node,
                    origin,
                    restore,
                });
            }
            (false, true) => self
                .semantics
                .modal_scopes
                .retain(|scope| scope.node != node || scope.origin != origin),
            _ => return,
        }
        self.bump_semantics_version();
        self.dirty.content_version += 1;
    }

    #[must_use]
    pub fn link_count(&self, node: NodeId) -> usize {
        match self.nodes.get(node.raw()).map(|record| &record.kind) {
            Some(NodeKind::Text(text)) if !text.is_editable() => text.interaction_ranges.len(),
            _ => 0,
        }
    }

    #[must_use]
    pub fn link_focus(&self) -> Option<(NodeId, usize)> {
        self.semantics.link_focus.filter(|(node, index)| {
            self.semantics.focused == Some(*node) && *index < self.link_count(*node)
        })
    }

    pub fn focus_link(&mut self, node: NodeId, index: usize) -> bool {
        if index >= self.link_count(node) || !self.set_focused(Some(node)) {
            return false;
        }
        if self.semantics.link_focus != Some((node, index)) {
            self.semantics.link_focus = Some((node, index));
            self.semantics.focus_generation = self.semantics.focus_generation.wrapping_add(1);
            self.touch_paint(node);
        }
        true
    }

    pub fn step_link_focus(&mut self, reverse: bool) -> bool {
        let Some((node, index)) = self.link_focus() else {
            return false;
        };
        let next = match reverse {
            true => index.checked_sub(1),
            false => Some(index + 1).filter(|next| *next < self.link_count(node)),
        };
        next.is_some_and(|next| self.focus_link(node, next))
    }

    pub fn enter_link_focus(&mut self, reverse: bool) {
        let Some(node) = self.semantics.focused else {
            return;
        };
        match (self.link_count(node), reverse) {
            (0, _) => {}
            (count, true) => {
                self.focus_link(node, count - 1);
            }
            (_, false) => {
                self.focus_link(node, 0);
            }
        }
    }

    #[must_use]
    pub fn active_modal_scope(&self) -> Option<NodeId> {
        self.semantics
            .modal_scopes
            .iter()
            .rev()
            .map(|scope| scope.node)
            .find(|node| self.nodes.contains(node.raw()) && !self.is_access_hidden(*node))
    }

    fn root_layer(&self, node: NodeId) -> Option<NodeId> {
        let mut current = node;
        loop {
            let parent = self.nodes.get(current.raw())?.parent?;
            if Some(parent) == self.root {
                return Some(current);
            }
            current = parent;
        }
    }

    fn layered_above(&self, scope: NodeId) -> Vec<NodeId> {
        let (Some(root), Some(layer)) = (self.root, self.root_layer(scope)) else {
            return Vec::new();
        };
        let children = self
            .nodes
            .get(root.raw())
            .map_or(&[][..], |record| record.children.as_slice());
        children
            .iter()
            .skip_while(|child| **child != layer)
            .skip(1)
            .copied()
            .collect()
    }

    #[must_use]
    pub fn in_modal_domain(&self, node: NodeId) -> bool {
        let Some(scope) = self.active_modal_scope() else {
            return true;
        };
        self.is_within(node, scope)
            || self
                .layered_above(scope)
                .into_iter()
                .any(|layer| self.is_within(node, layer))
    }

    pub(super) fn removed_scope_restore(&self, removed: NodeId) -> Option<NodeId> {
        self.semantics
            .modal_scopes
            .iter()
            .rev()
            .filter(|scope| self.is_within(scope.node, removed))
            .find_map(|scope| scope.restore)
            .filter(|restore| {
                self.nodes.contains(restore.raw()) && !self.is_within(*restore, removed)
            })
    }

    fn is_node_access_hidden(&self, node: NodeId) -> bool {
        self.topology.exiting.contains(&node)
            || self.semantics.access_hidden.contains(&node)
            || self
                .nodes
                .get(node.raw())
                .is_some_and(|record| record.semantics.hidden)
    }

    #[must_use]
    pub fn is_access_hidden(&self, mut node: NodeId) -> bool {
        loop {
            if self.is_node_access_hidden(node) {
                return true;
            }
            match self.nodes.get(node.raw()).and_then(|record| record.parent) {
                Some(parent) => node = parent,
                None => return false,
            }
        }
    }

    fn access_gate(&self) -> AccessGate {
        let Some(scope) = self.active_modal_scope() else {
            return AccessGate::Open;
        };
        let mut path = std::collections::HashSet::new();
        let mut current = self.nodes.get(scope.raw()).and_then(|record| record.parent);
        while let Some(id) = current {
            path.insert(id);
            current = self.nodes.get(id.raw()).and_then(|record| record.parent);
        }
        AccessGate::Scoped {
            scope,
            path,
            layered: self.layered_above(scope).into_iter().collect(),
        }
    }

    fn access_child_visible(&self, gate: &AccessGate, parent: NodeId, child: NodeId) -> bool {
        if self.is_node_access_hidden(child) {
            return false;
        }
        match gate {
            AccessGate::Open => true,
            AccessGate::Scoped {
                scope,
                path,
                layered,
            } => {
                !path.contains(&parent)
                    || child == *scope
                    || path.contains(&child)
                    || layered.contains(&child)
            }
        }
    }

    fn accessible_nodes(&self, gate: &AccessGate) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = self
            .root
            .filter(|root| !self.is_node_access_hidden(*root))
            .map_or(Vec::new(), |root| vec![root]);
        while let Some(id) = stack.pop() {
            out.push(id);
            if let Some(rec) = self.nodes.get(id.raw()) {
                stack.extend(
                    rec.children
                        .iter()
                        .rev()
                        .copied()
                        .filter(|child| self.access_child_visible(gate, id, *child)),
                );
            }
        }
        self.topology
            .visited
            .set(self.topology.visited.get() + out.len());
        out
    }

    pub fn emit_semantics(&self) -> Vec<SemanticNode> {
        let mut out = Vec::new();
        let gate = self.access_gate();
        let visible = self.accessible_nodes(&gate);
        let visible_set: HashSet<NodeId> = visible.iter().copied().collect();
        let modal = self.active_modal_scope();
        let active_descendant = visible.iter().copied().find(|id| {
            self.nodes
                .get(id.raw())
                .is_some_and(|record| record.semantics.active_descendant)
        });
        for id in visible {
            let Some(rec) = self.nodes.get(id.raw()) else {
                continue;
            };
            self.count_work(|work| work.semantics_nodes += 1);
            let mut label = rec.semantics.label.clone();
            let mut value_text = rec.semantics.value_text.clone();
            if label.is_empty() {
                match &rec.kind {
                    NodeKind::Text(text) if text.is_editable() => label = text.placeholder.clone(),
                    NodeKind::Text(text) if !text.password => label = text.text().to_owned(),
                    _ if matches!(
                        rec.semantics.role,
                        Role::Button
                            | Role::Checkbox
                            | Role::Tab
                            | Role::MenuItem
                            | Role::ComboBox
                            | Role::Option
                            | Role::Tooltip
                    ) =>
                    {
                        let mut pending = rec.children.iter().rev().copied().collect::<Vec<_>>();
                        let mut labels = Vec::new();
                        while let Some(child) = pending.pop() {
                            if let Some(child) = self.get(child) {
                                match &child.kind {
                                    NodeKind::Text(text) if !text.password => {
                                        labels.push(text.text())
                                    }
                                    _ => pending.extend(child.children.iter().rev().copied()),
                                }
                            }
                        }
                        label = labels.join(" ");
                    }
                    _ => {}
                }
            }
            if let NodeKind::Text(text) = &rec.kind
                && text.is_editable()
            {
                value_text = Some(if text.password {
                    "•".repeat(text.text().chars().count())
                } else {
                    text.text().to_owned()
                });
            }
            let bounds = self.visual_rect(id);
            let numeric_range = match rec.control.as_deref() {
                Some(crate::controls::Control::Slider(control)) => {
                    Some(aqua_core::NumericRangeSemantics {
                        min: control.range.min,
                        max: control.range.max,
                        step: control.range.step,
                        value: control.value,
                    })
                }
                Some(crate::controls::Control::Resize(control)) => {
                    Some(aqua_core::NumericRangeSemantics {
                        min: control.range.min,
                        max: control.range.max,
                        step: control.range.step,
                        value: control.value,
                    })
                }
                _ => rec.semantics.numeric_range,
            };
            let expanded =
                self.interaction_semantics(id)
                    .expanded
                    .or_else(|| match rec.control.as_deref() {
                        Some(crate::controls::Control::Select(control)) => Some(control.is_open()),
                        _ => None,
                    });
            let level = self
                .interaction_semantics(id)
                .level
                .or_else(|| match rec.semantics.role {
                    Role::Heading(level) => Some(usize::from(level)),
                    _ => None,
                });
            let node_active_descendant = match rec.control.as_deref() {
                Some(crate::controls::Control::SelectPopup(_)) => {
                    rec.children.iter().copied().find(|child| {
                        self.access_child_visible(&gate, id, *child)
                            && self
                                .nodes
                                .get(child.raw())
                                .is_some_and(|record| record.semantics.active_descendant)
                    })
                }
                Some(crate::controls::Control::Select(control)) if control.is_open() => {
                    active_descendant.filter(|active| {
                        self.nodes
                            .get(active.raw())
                            .and_then(|record| record.parent)
                            .and_then(|parent| self.nodes.get(parent.raw()))
                            .is_some_and(|parent| {
                                matches!(
                                    parent.control.as_deref(),
                                    Some(crate::controls::Control::SelectPopup(owner))
                                        if *owner == id
                                )
                            })
                    })
                }
                _ => active_descendant
                    .filter(|_| self.semantics.focused == Some(id))
                    .filter(|active| *active != id),
            };
            let role = match (rec.semantics.role, &rec.kind) {
                (Role::TextField, NodeKind::Text(text))
                    if text.is_editable() && text.multiline() =>
                {
                    Role::TextArea
                }
                (role, _) => role,
            };
            out.push(SemanticNode {
                node: id,
                role,
                label,
                description: rec.description.clone(),
                focused: self.semantics.focused == Some(id),
                disabled: self.is_disabled(id),
                selected: rec.semantics.selected,
                checked: self.interaction_semantics(id).checked,
                value_text,
                numeric_range,
                expanded,
                level,
                children: rec
                    .children
                    .iter()
                    .copied()
                    .filter(|child| self.access_child_visible(&gate, id, *child))
                    .collect(),
                bounds,
                collection: rec.semantics.collection.as_deref().copied(),
                focusable: rec.focusable && !self.is_disabled(id),
                live: rec.semantics.live,
                busy: rec.semantics.busy,
                modal: modal == Some(id),
                language: rec.semantics.language.clone(),
                scroll: self.scroll_offset(id).map(|offset| {
                    let limit = self.scroll_limit(id);
                    aqua_core::ScrollSemantics {
                        x: f64::from(offset.x),
                        y: f64::from(offset.y),
                        x_max: f64::from(limit.x),
                        y_max: f64::from(limit.y),
                    }
                }),
                active_descendant: node_active_descendant,
                described_by: self
                    .semantics
                    .described_by
                    .get(&id)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|target| visible_set.contains(target))
                    .collect(),
                context_menu: self.has_action(id, ActionKind::ShowContextMenu),
            });
        }
        out
    }

    /// Set whether a node can take keyboard focus (component behaviors such
    /// as buttons opt in; plain containers stay unfocused). Unknown nodes
    /// fail closed.
    pub fn set_focusable(&mut self, id: NodeId, focusable: bool) -> bool {
        let Some(rec) = self.nodes.get_mut(id.raw()) else {
            return false;
        };
        rec.focusable = focusable;
        let had_tooltip = rec.tooltip.is_some();
        let fallback = rec.parent;
        if !focusable && self.semantics.focused == Some(id) {
            self.semantics.focused = fallback;
            self.semantics.focus_generation = self.semantics.focus_generation.wrapping_add(1);
            self.semantics.pending_keyboard_activation = None;
            self.queue_interaction_focus(Some(id), fallback);
            if had_tooltip {
                self.commands.sink.push(UiCommand::HideTooltip {
                    node: id,
                    trigger: crate::popup::TooltipTrigger::Focus,
                });
            }
        }
        true
    }

    /// Whether the node or any ancestor is disabled. Disabled subtrees block
    /// activation, focus, and text input.
    #[must_use]
    pub fn is_disabled(&self, mut id: NodeId) -> bool {
        loop {
            match self.nodes.get(id.raw()) {
                None => return false,
                Some(rec) => {
                    if rec.semantics.disabled {
                        return true;
                    }
                    match rec.parent {
                        Some(p) => id = p,
                        None => return false,
                    }
                }
            }
        }
    }
}
