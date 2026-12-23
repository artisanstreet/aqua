use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use aqua_core::{NodeId, RawId};

use super::{LeafCtx, LeafText, NodeKind, NodeRecord, NodeSemantics, NodeSpec, UiTree};
use crate::style::{LayoutStyle, Paint};

/// Keyed-identity marker for reconciliation. Keys hash to `u64` with a fixed
/// seed so equal keys match within and across runs.
pub type KeyHash = u64;

pub(super) enum KeySlot {
    One(NodeId),
    Many(Vec<NodeId>),
    Unordered(Vec<NodeId>),
}

impl KeySlot {
    fn push(&mut self, id: NodeId) {
        match self {
            Self::One(first) => *self = Self::Many(vec![*first, id]),
            Self::Many(ids) | Self::Unordered(ids) => ids.push(id),
        }
    }

    fn mount(&mut self, id: NodeId) {
        match self {
            Self::One(first) => *self = Self::Unordered(vec![*first, id]),
            Self::Many(ids) => {
                let mut ids = std::mem::take(ids);
                ids.push(id);
                *self = Self::Unordered(ids);
            }
            Self::Unordered(ids) => ids.push(id),
        }
    }

    fn unmount(&mut self, id: NodeId) -> bool {
        match self {
            Self::One(only) => return *only == id,
            Self::Many(ids) | Self::Unordered(ids) => {
                ids.retain(|listed| *listed != id);
                if let [only] = ids.as_slice() {
                    *self = Self::One(*only);
                }
            }
        }
        false
    }

    fn first(&self) -> NodeId {
        match self {
            Self::One(id) => *id,
            Self::Many(ids) | Self::Unordered(ids) => ids[0],
        }
    }

    fn last(&self) -> NodeId {
        match self {
            Self::One(id) => *id,
            Self::Many(ids) | Self::Unordered(ids) => ids[ids.len() - 1],
        }
    }

    fn to_vec(&self) -> Vec<NodeId> {
        match self {
            Self::One(id) => vec![*id],
            Self::Many(ids) | Self::Unordered(ids) => ids.clone(),
        }
    }
}

/// Hash a user key with a fixed seed (deterministic within and across runs).
#[must_use]
pub fn hash_key(key: impl Hash) -> KeyHash {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut h);
    h.finish()
}

#[derive(Default)]
pub(super) struct TopologyState {
    pub(super) structure_epoch: u64,
    pub(super) key_index: RefCell<Option<HashMap<KeyHash, KeySlot>>>,
    pub(super) portal_roots: HashSet<NodeId>,
    pub(super) portal_order: Vec<NodeId>,
    pub(super) exiting: HashSet<NodeId>,
    pub(super) hoist_guards: Vec<(taffy::NodeId, taffy::NodeId)>,
    pub(super) visited: Cell<usize>,
}

impl UiTree {
    /// Mount a descriptor tree as the root, replacing any previous root.
    /// Structural replacement only; per-signal updates use commands and
    /// [`UiTree::sync_children`], never remounts.
    pub fn mount_spec(&mut self, spec: NodeSpec) -> NodeId {
        if let Some(old) = self.root {
            self.remove(old);
        }
        let id = self.build_spec(None, spec);
        self.structure_changed();
        self.root = Some(id);
        self.bump_layout();
        id
    }

    pub fn is_portal(&self, node: NodeId) -> bool {
        self.topology.portal_roots.contains(&node)
    }

    #[must_use]
    pub fn is_exiting(&self, node: NodeId) -> bool {
        self.topology.exiting.contains(&node)
    }

    #[must_use]
    pub fn exiting_nodes(&self) -> Vec<NodeId> {
        let mut nodes: Vec<NodeId> = self.topology.exiting.iter().copied().collect();
        nodes.sort_by_key(|node| node.raw().index);
        nodes
    }

    fn exit_motion_of(&self, node: NodeId) -> Option<aqua_style::motion::MotionRef> {
        self.paint(node)
            .and_then(|paint| paint.motion)
            .and_then(|spec| spec.presence.exit_motion())
    }

    fn begin_exit(&mut self, node: NodeId) -> bool {
        let Some(record) = self.get(node) else {
            return false;
        };
        let (Some(parent), Some(_)) = (record.parent, record.key) else {
            return false;
        };
        let mut style = record.style.clone();
        if self.exit_motion_of(node).is_none() {
            return false;
        }
        let (Some(rect), Some(parent_rect)) = (self.rect(node), self.rect(parent)) else {
            return false;
        };
        if self
            .semantics
            .focused
            .is_some_and(|focused| self.is_within(focused, node))
        {
            self.set_focused(Some(parent));
        }
        style.absolute = Some(crate::style::Absolute {
            left: crate::style::Offset::Px(rect.x - parent_rect.x),
            top: crate::style::Offset::Px(rect.y - parent_rect.y),
            right: crate::style::Offset::Auto,
            bottom: crate::style::Offset::Auto,
        });
        style.width = crate::style::Extent::Length(crate::style::Length::Px(rect.w));
        style.height = crate::style::Extent::Length(crate::style::Length::Px(rect.h));
        style.flex_grow = 0.0;
        style.flex_shrink = 0.0;
        self.set_style(node, style);
        self.set_hit_test_excluded(node, true);
        self.topology.exiting.insert(node);
        true
    }

    pub(crate) fn revive(&mut self, node: NodeId) {
        if self.topology.exiting.remove(&node) {
            self.set_hit_test_excluded(node, false);
        }
    }

    #[must_use]
    pub fn is_within(&self, mut node: NodeId, ancestor: NodeId) -> bool {
        loop {
            if node == ancestor {
                return true;
            }
            match self.get(node).and_then(|record| record.parent) {
                Some(parent) => node = parent,
                None => return false,
            }
        }
    }

    pub fn finish_exit(&mut self, node: NodeId) -> bool {
        self.topology.exiting.contains(&node) && self.remove(node)
    }

    pub fn portal_roots_in_paint_order(&self) -> &[NodeId] {
        &self.topology.portal_order
    }

    pub fn mark_portal(&mut self, node: NodeId) -> bool {
        if self.get(node).is_none_or(|record| record.parent.is_none())
            || !self.topology.portal_roots.insert(node)
        {
            return false;
        }
        self.topology.portal_order.push(node);
        self.scene.last_hit.take();
        true
    }

    pub(crate) fn content_children(&self, node: NodeId) -> Vec<NodeId> {
        self.get(node)
            .map(|record| {
                record
                    .children
                    .iter()
                    .copied()
                    .filter(|child| {
                        !self.topology.portal_roots.contains(child)
                            && !self.topology.exiting.contains(child)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn retained_children(&self, node: NodeId) -> Vec<NodeId> {
        self.get(node)
            .map(|record| {
                record
                    .children
                    .iter()
                    .copied()
                    .filter(|child| !self.topology.portal_roots.contains(child))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Keyed reconciliation of a parent's children against new descriptors:
    /// nodes with equal keys are reused in place (editing state, focus, and
    /// per-row effect scopes keyed by [`NodeId`] survive), new keys insert,
    /// missing keys remove with disposal, and order follows the descriptors.
    /// Unkeyed (`key == None`) children reconcile positionally. A node whose
    /// kind discriminant changes is replaced, not morphed. Text nodes follow
    /// uncontrolled-editor semantics: a reused editable node keeps its live
    /// model, caret, selection, and undo history (descriptor text is the
    /// mount-time default; explicit changes flow through `SetText`
    /// bindings), while static labels take the descriptor text.
    pub fn sync_children(&mut self, parent: NodeId, children: Vec<NodeSpec>) -> Vec<NodeId> {
        let portals: Vec<_> = self
            .get(parent)
            .map(|record| {
                record
                    .children
                    .iter()
                    .copied()
                    .filter(|child| self.topology.portal_roots.contains(child))
                    .collect()
            })
            .unwrap_or_default();
        let old = self.retained_children(parent);
        // Index old children by key; unkeyed fall back to positional reuse.
        let mut by_key: HashMap<KeyHash, NodeId> = HashMap::with_capacity(old.len());
        let mut unkeyed: Vec<NodeId> = Vec::new();
        for id in &old {
            match self.get(*id).and_then(|r| r.key) {
                Some(k) => {
                    by_key.insert(k, *id);
                }
                None => unkeyed.push(*id),
            }
        }
        // O(1) old-position lookup: the previous code scanned `old` per reuse
        // (`O(n^2)` for large keyed lists such as non-virtualized collections).
        let old_index: HashMap<RawId, usize> = old
            .iter()
            .enumerate()
            .map(|(i, id)| (id.raw(), i))
            .collect();
        let mut reused = vec![false; old.len()];
        let mut out: Vec<Option<NodeId>> = Vec::with_capacity(children.len());
        let mut unkeyed_cursor = 0;
        let mut pending: Vec<NodeSpec> = Vec::new();
        let mut evicted: Vec<NodeId> = Vec::new();
        for spec in children {
            let reuse = match spec.key {
                Some(k) => by_key.remove(&k),
                None => {
                    // Positional: next surviving unkeyed old child.
                    while unkeyed_cursor < unkeyed.len()
                        && !self.nodes.contains(unkeyed[unkeyed_cursor].raw())
                    {
                        unkeyed_cursor += 1;
                    }
                    if unkeyed_cursor < unkeyed.len() {
                        let id = unkeyed[unkeyed_cursor];
                        unkeyed_cursor += 1;
                        Some(id)
                    } else {
                        None
                    }
                }
            };
            match reuse {
                Some(id) if self.kind_matches(id, &spec.kind) => {
                    if let Some(&i) = old_index.get(&id.raw()) {
                        reused[i] = true;
                    }
                    self.revive(id);
                    self.update_spec(id, spec);
                    out.push(Some(id));
                }
                _ => {
                    // Fresh or kind-changed: schedule the stale node for batch
                    // removal before replacements mount so its slot (and any
                    // per-row scope keyed to it) disposes first.
                    if let Some(stale) = reuse {
                        evicted.push(stale);
                        if let Some(&i) = old_index.get(&stale.raw()) {
                            reused[i] = true; // accounted for; do not drop again
                        }
                    }
                    pending.push(spec);
                    out.push(None);
                }
            }
        }
        let mut lingering: Vec<NodeId> = Vec::new();
        for (id, used) in old.iter().zip(reused.iter()) {
            if !used {
                if self.topology.exiting.contains(id) || self.begin_exit(*id) {
                    lingering.push(*id);
                } else {
                    evicted.push(*id);
                }
            }
        }
        self.remove_children_batch(parent, &evicted);
        let mut fresh = pending.into_iter();
        let mut built: Vec<NodeId> = Vec::with_capacity(out.len());
        for slot in out {
            match slot {
                Some(id) => built.push(id),
                None => {
                    let spec = fresh.next().expect("pending spec per placeholder");
                    built.push(self.build_detached(spec));
                }
            }
        }
        let content = built.clone();
        self.seat_children(parent, &old, built, &lingering, portals);
        content
    }

    fn seat_children(
        &mut self,
        parent: NodeId,
        old: &[NodeId],
        mut built: Vec<NodeId>,
        lingering: &[NodeId],
        portals: Vec<NodeId>,
    ) -> bool {
        for node in lingering {
            let before = old.iter().position(|id| id == node).unwrap_or(0);
            let anchor = old[..before]
                .iter()
                .rev()
                .find_map(|id| built.iter().position(|kept| kept == id));
            built.insert(anchor.map_or(0, |at| at + 1), *node);
        }
        built.extend(portals.into_iter().filter(|node| self.get(*node).is_some()));
        if self
            .get(parent)
            .is_some_and(|record| record.children == built)
        {
            return false;
        }
        let seated: HashMap<NodeId, usize> = old
            .iter()
            .enumerate()
            .map(|(index, id)| (*id, index))
            .collect();
        let retained: Vec<usize> = built
            .iter()
            .filter_map(|id| seated.get(id).copied())
            .collect();
        if retained.is_sorted() {
            self.children_changed();
        } else {
            self.structure_changed();
        }
        self.seat_in_taffy(parent, &built);
        for &id in &built {
            if let Some(rec) = self.nodes.get_mut(id.raw()) {
                rec.parent = Some(parent);
            }
            if !seated.contains_key(&id) {
                self.index_mounted(id);
            }
        }
        if let Some(rec) = self.nodes.get_mut(parent.raw()) {
            rec.children = built;
            rec.dirty_layout = true;
        }
        self.mark_layout_dirty(parent);
        true
    }

    pub(super) fn seat_in_taffy(&mut self, parent: NodeId, children: &[NodeId]) {
        let Some(&container) = self.layout.tmap.get(&parent.raw()) else {
            return;
        };
        let guards = self
            .topology
            .hoist_guards
            .iter()
            .filter(|(owner, _)| *owner == container)
            .map(|(_, guard)| *guard);
        let seated: Vec<taffy::NodeId> = guards
            .chain(
                children
                    .iter()
                    .filter_map(|id| self.layout.tmap.get(&id.raw()).copied()),
            )
            .collect();
        self.layout
            .taffy
            .set_children(container, &seated)
            .expect("invariant: taffy knows every mapped container");
    }

    pub(crate) fn arrange_children(
        &mut self,
        parent: NodeId,
        order: Vec<NodeId>,
        leaving: &HashSet<NodeId>,
    ) -> bool {
        let Some(record) = self.get(parent) else {
            return false;
        };
        let (portals, old): (Vec<_>, Vec<_>) = record
            .children
            .iter()
            .copied()
            .partition(|child| self.topology.portal_roots.contains(child));
        let kept: HashSet<NodeId> = order.iter().copied().collect();
        let (mut lingering, mut evicted) = (Vec::new(), Vec::new());
        for id in old.iter().copied().filter(|id| !kept.contains(id)) {
            if self.topology.exiting.contains(&id) || (leaving.contains(&id) && self.begin_exit(id))
            {
                lingering.push(id);
            } else {
                evicted.push(id);
            }
        }
        self.remove_children_batch(parent, &evicted);
        self.seat_children(parent, &old, order, &lingering, portals) || !evicted.is_empty()
    }

    pub(crate) fn build_row(&mut self, spec: NodeSpec) -> NodeId {
        self.build_detached(spec)
    }

    pub(crate) fn adopt_child(&mut self, parent: NodeId, child: NodeId) {
        self.structure_changed();
        if let Some(previous) = self.get(child).and_then(|record| record.parent) {
            if let Some(record) = self.nodes.get_mut(previous.raw()) {
                record.children.retain(|id| *id != child);
            }
            self.mark_layout_dirty(previous);
        }
        let mut children = self
            .get(parent)
            .expect("invariant: a node is only adopted by a live parent")
            .children
            .clone();
        children.push(child);
        self.seat_in_taffy(parent, &children);
        if let Some(record) = self.nodes.get_mut(child.raw()) {
            record.parent = Some(parent);
        }
        if let Some(record) = self.nodes.get_mut(parent.raw()) {
            record.children = children;
        }
        self.mark_layout_dirty(parent);
    }

    fn build_detached(&mut self, spec: NodeSpec) -> NodeId {
        let control = spec.control;
        let key = spec.key;
        let style = spec.style;
        let paint = spec.paint;
        let kind = spec.kind;
        let children = spec.children;
        self.timeline.motion_declared |= paint.motion.is_some()
            || matches!(&kind, NodeKind::Box(content) if content.paint_ref().motion.is_some());
        let focusable = matches!(kind, NodeKind::Text(ref t) if t.is_editable())
            || control.as_deref().is_some_and(|control| {
                matches!(
                    control,
                    crate::controls::Control::Slider(_)
                        | crate::controls::Control::Select(_)
                        | crate::controls::Control::Resize(_)
                )
            });
        let text_scale = self.text.scale;
        let ctx = match kind {
            NodeKind::Text(ref t) => LeafCtx {
                text: Some(Box::new(LeafText {
                    text: t.display_text(),
                    font_size: t.font_size * text_scale,
                    text_style: t.effective_text_style_scaled(text_scale),
                    spans: t.shaping_spans_scaled(text_scale),
                    multiline: t.multiline(),
                    memo: None,
                })),
            },
            _ => LeafCtx { text: None },
        };
        let tnode = self
            .layout
            .taffy
            .new_leaf_with_context(crate::style::to_taffy(&style), ctx)
            .expect("taffy leaf insertion is infallible");
        let paint_slot = (!matches!(&kind, NodeKind::Box(_)) && paint != Paint::default())
            .then(|| Box::new(paint));
        let initial_painter = match &kind {
            NodeKind::Canvas(c) => c.painter,
            _ => None,
        };
        let id = NodeId::from_raw(self.nodes.insert(NodeRecord {
            bounds: None,
            plain_bindings: false,
            style_identity: None,
            control,
            kind,
            style,
            paint_slot,
            children: Vec::new(),
            parent: None,
            dirty_layout: true,
            dirty_paint: true,
            paint_rev: self.dirty.content_version + 1,
            focusable,
            tab_index: 0,
            keyboard_release_activation: false,
            description: None,
            debug_selector: None,
            tooltip: None,
            opens_menu: false,
            hit_test_excluded: false,
            key,
            semantics: NodeSemantics::default(),
        }));
        if let Some(pid) = initial_painter {
            self.retain_painter(pid);
        }
        self.layout.tmap.insert(id.raw(), tnode);
        if self
            .get(id)
            .is_some_and(|record| matches!(record.kind, NodeKind::Text(_)))
        {
            self.text.index.candidates.insert(id);
        }
        for child in children {
            let cid = self.build_detached(child);
            self.link_child(id, cid);
        }
        if let Some(paint) = self.paint(id).filter(|paint| paint.timeline.is_some()) {
            self.set_paint(id, paint);
        }
        id
    }

    /// Build a descriptor subtree, attaching the root under `parent`.
    fn build_spec(&mut self, parent: Option<NodeId>, spec: NodeSpec) -> NodeId {
        let id = self.build_detached(spec);
        if let Some(p) = parent {
            self.attach(p, id);
        }
        id
    }

    fn guard_hoisted_children(&mut self, parent: taffy::NodeId) {
        let guard = self
            .layout
            .taffy
            .new_leaf_with_context(taffy::Style::default(), LeafCtx { text: None })
            .expect("taffy leaf insertion is infallible");
        if self.layout.taffy.add_child(parent, guard).is_ok() {
            self.topology.hoist_guards.push((parent, guard));
        } else {
            let _ = self.layout.taffy.remove(guard);
        }
    }

    pub(super) fn release_replaced_hoist_guards(&mut self) {
        for (parent, guard) in std::mem::take(&mut self.topology.hoist_guards) {
            let replaced = self
                .layout
                .taffy
                .parent(guard)
                .and_then(|parent| self.layout.taffy.children(parent).ok())
                .is_some_and(|kids| kids.len() > 1);
            if replaced {
                let _ = self.layout.taffy.remove(guard);
            } else {
                self.topology.hoist_guards.push((parent, guard));
            }
        }
    }

    pub(super) fn release_hoist_guards(&mut self) {
        for (_, guard) in std::mem::take(&mut self.topology.hoist_guards) {
            let _ = self.layout.taffy.remove(guard);
        }
    }

    /// Detach a taffy child only when it is actually attached to `parent`.
    /// Taffy's `remove_child` fails on a child/parent link that does not
    /// exist — e.g. a fresh detached node being spliced into an order, or a
    /// node whose taffy parent already changed. Never call `remove_child`
    /// without this guard.
    fn detach_child(&mut self, parent: taffy::NodeId, child: taffy::NodeId) {
        if self.layout.taffy.parent(child) == Some(parent) {
            let _ = self.layout.taffy.remove_child(parent, child);
        }
    }

    /// Insert a descriptor subtree under `parent` at `index`. The fresh
    /// subtree is detached by construction, so reorder never removes a node
    /// that was never attached (see [`UiTree::detach_child`]).
    pub fn insert_spec(&mut self, parent: NodeId, index: usize, spec: NodeSpec) -> Option<NodeId> {
        self.get(parent)?;
        let id = self.build_detached(spec);
        let pt = match self.layout.tmap.get(&parent.raw()) {
            Some(&p) => p,
            None => return Some(id),
        };
        // Splice into retained order and taffy order at the same position.
        let mut kids = self
            .get(parent)
            .map(|r| r.children.clone())
            .unwrap_or_default();
        let at = index.min(kids.len());
        kids.insert(at, id);
        // Detach only attached children; the fresh node has no taffy parent.
        let attached: Vec<taffy::NodeId> = kids
            .iter()
            .filter_map(|k| self.layout.tmap.get(&k.raw()).copied())
            .collect();
        for t in attached {
            self.detach_child(pt, t);
        }
        for k in &kids {
            if let Some(&t) = self.layout.tmap.get(&k.raw()) {
                self.layout.taffy.add_child(pt, t).expect("taffy insert");
            }
        }
        self.structure_changed();
        if let Some(rec) = self.nodes.get_mut(parent.raw()) {
            rec.children = kids;
            rec.dirty_layout = true;
        }
        if let Some(rec) = self.nodes.get_mut(id.raw()) {
            rec.parent = Some(parent);
        }
        self.mark_layout_dirty(parent);
        Some(id)
    }

    /// Reorder `child` within `parent` to `index`.
    pub fn move_child(&mut self, parent: NodeId, child: NodeId, index: usize) -> bool {
        let mut kids = match self.get(parent) {
            Some(r) => r.children.clone(),
            None => return false,
        };
        let Some(pos) = kids.iter().position(|c| *c == child) else {
            return false;
        };
        kids.remove(pos);
        kids.insert(index.min(kids.len()), child);
        if let Some(&pt) = self.layout.tmap.get(&parent.raw()) {
            let attached: Vec<taffy::NodeId> = self
                .get(parent)
                .map(|r| r.children.clone())
                .unwrap_or_default()
                .iter()
                .filter_map(|k| self.layout.tmap.get(&k.raw()).copied())
                .collect();
            for t in attached {
                self.detach_child(pt, t);
            }
            for k in &kids {
                if let Some(&t) = self.layout.tmap.get(&k.raw()) {
                    self.layout.taffy.add_child(pt, t).expect("taffy move");
                }
            }
        }
        self.structure_changed();
        if let Some(rec) = self.nodes.get_mut(parent.raw()) {
            rec.children = kids;
            rec.dirty_layout = true;
        }
        self.mark_layout_dirty(parent);
        true
    }

    /// Insert a node, optionally under `parent` (appends to paint order).
    /// Prefer [`UiTree::mount_spec`]/[`UiTree::sync_children`] for
    /// descriptor-driven use.
    pub fn insert(&mut self, parent: Option<NodeId>, kind: NodeKind, style: LayoutStyle) -> NodeId {
        let id = self.build_detached(NodeSpec {
            kind,
            style,
            paint: Paint::default(),
            key: None,
            collection_managed: false,
            preserve_scroll_offset: false,
            control: None,
            children: Vec::new(),
        });
        if let Some(p) = parent {
            self.attach(p, id);
        } else if self.root.is_none() {
            self.structure_changed();
            self.root = Some(id);
        }
        id
    }

    /// Attach an existing root-less node under `parent`.
    pub fn attach(&mut self, parent: NodeId, child: NodeId) {
        if self.link_child(parent, child) {
            self.structure_changed();
            self.mark_layout_dirty(parent);
        }
    }

    fn link_child(&mut self, parent: NodeId, child: NodeId) -> bool {
        let (pt, ct) = match (
            self.layout.tmap.get(&parent.raw()),
            self.layout.tmap.get(&child.raw()),
        ) {
            (Some(&p), Some(&c)) => (p, c),
            _ => return false,
        };
        self.layout.taffy.add_child(pt, ct).expect("taffy attach");
        if let Some(rec) = self.nodes.get_mut(parent.raw()) {
            rec.children.push(child);
            rec.dirty_layout = true;
        }
        if let Some(rec) = self.nodes.get_mut(child.raw()) {
            rec.parent = Some(parent);
            rec.dirty_layout = true;
        }
        true
    }

    fn teardown_node(
        &mut self,
        n: NodeId,
        focus_fallback: Option<NodeId>,
        stack: &mut Vec<NodeId>,
    ) {
        if self.semantics.focused == Some(n) {
            self.semantics.focused = focus_fallback;
        }
        if self.semantics.hidden_focus == Some(n) {
            self.semantics.hidden_focus = focus_fallback;
        }
        if !self.semantics.modal_scopes.is_empty() {
            self.semantics.modal_scopes.retain(|scope| scope.node != n);
        }
        if let Some(rec) = self.nodes.get(n.raw()) {
            stack.extend(rec.children.iter().copied());
        }
        if let Some(t) = self.layout.tmap.remove(&n.raw()) {
            let _ = self.layout.taffy.remove(t);
        }
        if !self.topology.portal_roots.is_empty() {
            self.topology.portal_roots.remove(&n);
        }
        if !self.topology.exiting.is_empty() {
            self.topology.exiting.remove(&n);
        }
        if !self.semantics.access_hidden.is_empty() {
            self.semantics.access_hidden.remove(&n);
        }
        if !self.topology.portal_order.is_empty() {
            self.topology.portal_order.retain(|node| *node != n);
        }
        self.semantics.described_by.remove(&n);
        self.semantics.described_by.retain(|_, targets| {
            targets.retain(|target| *target != n);
            !targets.is_empty()
        });
        self.remove_interaction(n);
        self.control_router.remove_node(n);
        self.control_skins.remove(&n);
        self.roving.remove(&n);
        self.cancel_input_node(n);
        self.text.index.candidates.remove(&n);
        if self.text.index.viewport.remove(&n) {
            self.text.index.revision = self.text.index.revision.wrapping_add(1);
        }
        if self.text.index.selection.remove(&n) {
            self.text.index.selection_changes.insert(n);
        }
        if !self.layout.region_layouts.is_empty() {
            self.layout.region_layouts.remove(&n);
        }
        if !self.layout.pending_region_layouts.is_empty() {
            self.layout.pending_region_layouts.remove(&n);
        }
        self.dirty.update_log.forget(n);
        if !self.layout.boundaries.is_empty() {
            self.layout.boundaries.remove(&n);
        }
        if !self.layout.pending_boundaries.is_empty() {
            self.layout.pending_boundaries.remove(&n);
        }
        if !self.layout.regions.is_empty() {
            self.layout.regions.remove(&n);
        }
        if !self.dirty.paint_changes.is_empty() {
            self.dirty.paint_changes.remove(&n);
        }
        if !self.dirty.own_paint_changes.is_empty() {
            self.dirty.own_paint_changes.remove(&n);
        }
        if let Some(slot) = self
            .scene
            .emission_contexts
            .borrow_mut()
            .get_mut(n.raw().index as usize)
        {
            *slot = None;
        }
        self.layout.content.remove(&n.raw());
        self.commands.actions.remove(&n.raw());
        self.observe.prepaints.remove(&n.raw());
        self.observe.observers.remove(&n.raw());
        self.commands.bound_actions.remove(&n.raw());
        if let Ok(rec) = self.nodes.remove(n.raw())
            && let NodeKind::Canvas(canvas) = rec.kind
            && let Some(pid) = canvas.painter
        {
            self.release_painter(pid);
        }
    }

    pub(crate) fn remove_children_batch(&mut self, parent: NodeId, children: &[NodeId]) -> usize {
        if children.is_empty() || !self.nodes.contains(parent.raw()) {
            return 0;
        }
        let mut evicted_set: HashSet<RawId> = HashSet::with_capacity(children.len());
        let mut roots: Vec<(NodeId, Option<NodeId>)> = Vec::with_capacity(children.len());
        let mut any_out_of_flow = false;
        let has_modal_scopes = !self.semantics.modal_scopes.is_empty();
        for &child in children {
            let Some(rec) = self.nodes.get(child.raw()) else {
                continue;
            };
            if rec.parent != Some(parent) || !evicted_set.insert(child.raw()) {
                continue;
            }
            any_out_of_flow |= rec.style.absolute.is_some();
            let fallback = if has_modal_scopes {
                self.removed_scope_restore(child).or(Some(parent))
            } else {
                Some(parent)
            };
            roots.push((child, fallback));
        }
        if roots.is_empty() {
            return 0;
        }
        let previous_focus = self.semantics.focused;
        if let Some(&pt) = self.layout.tmap.get(&parent.raw()) {
            let evicted_taffy: HashSet<taffy::NodeId> = roots
                .iter()
                .filter_map(|(child, _)| self.layout.tmap.get(&child.raw()).copied())
                .collect();
            if !evicted_taffy.is_empty()
                && let Ok(current) = self.layout.taffy.children(pt)
            {
                let remaining: Vec<taffy::NodeId> = current
                    .into_iter()
                    .filter(|ct| !evicted_taffy.contains(ct))
                    .collect();
                let _ = self.layout.taffy.set_children(pt, &remaining);
                if any_out_of_flow && remaining.is_empty() {
                    self.guard_hoisted_children(pt);
                }
            }
        }
        self.children_changed();
        for (child, _) in &roots {
            self.unindex_unmounted(*child);
        }
        if let Some(prec) = self.nodes.get_mut(parent.raw()) {
            prec.children.retain(|c| !evicted_set.contains(&c.raw()));
        }
        self.mark_layout_dirty(parent);

        let mut stack = Vec::with_capacity(roots.len());
        for (root_child, focus_fallback) in &roots {
            stack.push(*root_child);
            while let Some(n) = stack.pop() {
                self.teardown_node(n, *focus_fallback, &mut stack);
            }
        }
        if let Some(focused) = self.semantics.focused
            && !self.nodes.contains(focused.raw())
        {
            self.semantics.focused = Some(parent);
        }
        if self
            .semantics
            .hidden_focus
            .is_some_and(|node| !self.nodes.contains(node.raw()))
        {
            self.semantics.hidden_focus = Some(parent);
        }
        if !self.commands.press_captures.is_empty() {
            self.commands
                .press_captures
                .retain(|_, n| self.nodes.contains(n.raw()));
        }
        if previous_focus != self.semantics.focused {
            self.semantics.focus_generation = self.semantics.focus_generation.wrapping_add(1);
            self.semantics.pending_keyboard_activation = None;
            self.semantics.link_focus = None;
        }
        self.queue_interaction_focus(previous_focus, self.semantics.focused);
        roots.len()
    }

    pub fn remove(&mut self, id: NodeId) -> bool {
        let Some(rec) = self.nodes.get(id.raw()) else {
            return false;
        };
        let out_of_flow = rec.style.absolute.is_some();
        let focus_fallback = self.removed_scope_restore(id).or(rec.parent);
        let previous_focus = self.semantics.focused;
        if self.semantics.focused == Some(id) {
            self.semantics.focused = focus_fallback;
        }
        if let Some(p) = rec.parent {
            if let (Some(&pt), Some(&ct)) = (
                self.layout.tmap.get(&p.raw()),
                self.layout.tmap.get(&id.raw()),
            ) {
                self.detach_child(pt, ct);
                if out_of_flow
                    && self
                        .layout
                        .taffy
                        .children(pt)
                        .is_ok_and(|kids| kids.is_empty())
                {
                    self.guard_hoisted_children(pt);
                }
            }
            self.structure_changed();
            if let Some(prec) = self.nodes.get_mut(p.raw()) {
                prec.children.retain(|c| *c != id);
            }

            self.mark_layout_dirty(p);
        } else if self.root == Some(id) {
            self.structure_changed();
            self.root = None;
            self.bump_layout();
        }

        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            self.teardown_node(n, focus_fallback, &mut stack);
        }

        if !self.commands.press_captures.is_empty() {
            self.commands
                .press_captures
                .retain(|_, n| self.nodes.contains(n.raw()));
        }
        if previous_focus != self.semantics.focused {
            self.semantics.focus_generation = self.semantics.focus_generation.wrapping_add(1);
            self.semantics.pending_keyboard_activation = None;
            self.semantics.link_focus = None;
        }
        self.queue_interaction_focus(previous_focus, self.semantics.focused);
        true
    }

    fn structure_changed(&mut self) {
        self.children_changed();
        self.topology.key_index.get_mut().take();
    }

    fn children_changed(&mut self) {
        self.scene.last_hit.take();
        self.invalidate_fill_changes();
        self.topology.structure_epoch += 1;
    }

    pub fn structure_epoch(&self) -> u64 {
        self.topology.structure_epoch
    }

    fn with_key_slot<R>(&self, key: KeyHash, read: impl FnOnce(Option<&KeySlot>) -> R) -> R {
        let mut index = self.topology.key_index.borrow_mut();
        let map = index.get_or_insert_with(|| {
            let ids = self.traverse();
            let mut map: HashMap<KeyHash, KeySlot> = HashMap::with_capacity(ids.len() / 4);
            for id in ids {
                if let Some(key) = self.nodes.get(id.raw()).and_then(|record| record.key) {
                    match map.entry(key) {
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            entry.insert(KeySlot::One(id));
                        }
                        std::collections::hash_map::Entry::Occupied(mut entry) => {
                            entry.get_mut().push(id);
                        }
                    }
                }
            }
            map
        });
        if let Some(slot) = map.get_mut(&key)
            && let KeySlot::Unordered(ids) = slot
        {
            let mut ids = std::mem::take(ids);
            ids.sort_by_cached_key(|id| self.paint_path(*id));
            *slot = KeySlot::Many(ids);
        }
        read(map.get(&key))
    }

    fn paint_path(&self, id: NodeId) -> Vec<usize> {
        let mut path = Vec::new();
        let mut child = id;
        while let Some(parent) = self.get(child).and_then(|record| record.parent) {
            path.extend(
                self.get(parent).and_then(|record| {
                    record.children.iter().position(|sibling| *sibling == child)
                }),
            );
            child = parent;
        }
        path.reverse();
        path
    }

    fn keyed_nodes(&self, root: NodeId) -> Vec<(KeyHash, NodeId)> {
        let mut keyed = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if let Some(record) = self.get(id) {
                keyed.extend(record.key.map(|key| (key, id)));
                stack.extend(record.children.iter().copied());
            }
        }
        keyed
    }

    fn index_mounted(&mut self, root: NodeId) {
        if self.topology.key_index.get_mut().is_none() {
            return;
        }
        let keyed = self.keyed_nodes(root);
        if let Some(index) = self.topology.key_index.get_mut() {
            for (key, id) in keyed {
                match index.entry(key) {
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(KeySlot::One(id));
                    }
                    std::collections::hash_map::Entry::Occupied(mut entry) => {
                        entry.get_mut().mount(id);
                    }
                }
            }
        }
    }

    fn unindex_unmounted(&mut self, root: NodeId) {
        if self.topology.key_index.get_mut().is_none() {
            return;
        }
        let keyed = self.keyed_nodes(root);
        if let Some(index) = self.topology.key_index.get_mut() {
            for (key, id) in keyed {
                if index.get_mut(&key).is_some_and(|slot| slot.unmount(id)) {
                    index.remove(&key);
                }
            }
        }
    }

    pub fn nodes_with_key(&self, key: KeyHash) -> Vec<NodeId> {
        self.with_key_slot(key, |slot| slot.map_or_else(Vec::new, KeySlot::to_vec))
    }

    pub fn last_node_with_key(&self, key: KeyHash) -> Option<NodeId> {
        self.with_key_slot(key, |slot| slot.map(KeySlot::last))
    }

    pub fn sole_node_with_key(&self, key: KeyHash) -> Option<NodeId> {
        self.with_key_slot(key, |slot| match slot {
            Some(KeySlot::One(id)) => Some(*id),
            _ => None,
        })
    }

    pub fn find_by_key(&self, key: KeyHash) -> Option<NodeId> {
        self.with_key_slot(key, |slot| slot.map(KeySlot::first))
    }
}
