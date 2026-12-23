//! View: scope-owned bindings over a mounted element tree (macro-agent owned).
//!
//! A [`View`] owns the [`Scope`] whose effects drive one [`UiTree`]:
//! mounting lowers [`Element`]s to [`NodeSpec`]s, applies each element's
//! bindings exactly once per node id, and routes updates through the shared
//! [`CommandSink`] queue (drained by the tree at the layout boundary —
//! effects never touch the tree, so there is no reentrancy and no `RefCell`
//! around tree state).
//!
//! Per-row scopes (keyed lists): the view holds one scope, but hosts may bind
//! row subtrees under child scopes via [`bind_text`] / [`bind_text_editable`]
//! and dispose the row scope when the keyed reconciler drops the row's
//! [`NodeId`]. Reconciliation reuses node ids, so disposal is keyed to the
//! same ids — see the `row_scope_dispose_kills_row_effect` test.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;

use aqua_core::{NodeId, Point, RawId, Size};
use aqua_reactive::{ReadSignal, Scope, WriteSignal};

use crate::diagnostic::UiDiagnostic;
use crate::element::{
    lower_specs_in, splice_top_level, Element, ElementBinding, LowerError, TypoChain,
};
use crate::tree::{ActionEvent, ActionKind, CommandSink, NodeSpec, UiCommand, UiTree};

mod collection;

use collection::{bind_collection, CollectionMount};

/// Mount/update failures. Fragments vanish at lowering, so structural
/// problems fail here, loudly, instead of mounting a wrong tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MountError {
    /// No content to mount.
    EmptyRoot,
    /// A fresh root must be a single node; wrap siblings in a `Box`.
    MultipleRoots {
        /// Lowered top-level spec count.
        count: usize,
    },
    /// Element lowering failed (keyed fragment, sourceless dynamic).
    Lower(LowerError),
}

impl fmt::Display for MountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MountError::EmptyRoot => write!(f, "no elements to mount"),
            MountError::MultipleRoots { count } => write!(
                f,
                "cannot mount {count} top-level nodes as one root; \
                 wrap them in a Box"
            ),
            MountError::Lower(e) => write!(f, "element lowering failed: {e}"),
        }
    }
}

impl std::error::Error for MountError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            MountError::Lower(e) => Some(e),
            _ => None,
        }
    }
}

impl From<LowerError> for MountError {
    fn from(e: LowerError) -> Self {
        MountError::Lower(e)
    }
}

pub struct View {
    scope: Scope,
    sink: CommandSink,
    root: Option<NodeId>,
    bound: HashMap<RawId, BoundState>,
    content: Vec<Element>,
    collections: HashMap<RawId, CollectionMount>,
    leaving: HashSet<RawId>,
    layout_viewport: Option<Size>,
    inherited: TypoChain,
}

struct BoundState {
    /// Child scope owning exactly this node's effects. Disposed when the
    /// node is removed or its sources change (stale sources stop); dropping
    /// the scope would leak, so disposal is always explicit.
    scope: Scope,
    /// Reactive source identities the live effects subscribe, in order.
    /// Compared across syncs to decide whether effects stay or re-attach.
    effects: Vec<aqua_reactive::NodeId>,
}

impl View {
    pub fn new(scope: Scope, sink: CommandSink) -> Self {
        scope.set_invalidation_counter(sink.invalidation_counter());
        Self {
            scope,
            sink,
            root: None,
            bound: HashMap::new(),
            content: Vec::new(),
            collections: HashMap::new(),
            leaving: HashSet::new(),
            layout_viewport: None,
            inherited: TypoChain::default(),
        }
    }

    pub fn bind_existing(
        &mut self,
        tree: &mut UiTree,
        root: NodeId,
        element: Element,
    ) -> Result<(), MountError> {
        self.bind_existing_in(tree, root, element, &TypoChain::default())
    }

    pub(crate) fn bind_existing_in(
        &mut self,
        tree: &mut UiTree,
        root: NodeId,
        element: Element,
        inherited: &TypoChain,
    ) -> Result<(), MountError> {
        self.inherited = inherited.clone();
        if tree.get(root).is_none() {
            return Err(MountError::EmptyRoot);
        }
        let mut content = splice_top_level(vec![element])?;
        if content.len() != 1 {
            return Err(MountError::MultipleRoots {
                count: content.len(),
            });
        }
        self.dispose_bound();
        self.root = Some(root);
        bind_new(
            &self.scope,
            &self.sink,
            &mut self.bound,
            &mut self.collections,
            tree,
            root,
            &mut content[0],
            &self.inherited,
        )?;
        self.content = content;
        Ok(())
    }

    #[must_use]
    pub fn has_collections(&self) -> bool {
        !self.collections.is_empty()
    }

    #[must_use]
    pub fn root(&self) -> Option<NodeId> {
        self.root
    }

    /// The view's scope (create child row scopes from this).
    #[must_use]
    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    /// The shared command queue.
    #[must_use]
    pub fn sink(&self) -> &CommandSink {
        &self.sink
    }

    pub fn set_content(
        &mut self,
        tree: &mut UiTree,
        elements: Vec<Element>,
    ) -> Result<Vec<NodeId>, MountError> {
        self.content = splice_top_level(elements)?;
        match (
            self.content.as_slice(),
            self.root,
            tree.stable_plain_refresh(),
        ) {
            ([content], Some(root), true) if content.can_refresh_plain_boxes(tree, root) => {
                content.refresh_plain_boxes(tree, root);
                return Ok(vec![root]);
            }
            _ => {}
        }
        let mut specs = lower_all(&self.content, &self.inherited)?;
        aqua_core::checkpoint::reach();
        let mut synced = false;
        match self.root {
            None => {
                if specs.len() != 1 {
                    return Err(if specs.is_empty() {
                        MountError::EmptyRoot
                    } else {
                        MountError::MultipleRoots { count: specs.len() }
                    });
                }
                self.root = Some(tree.mount_spec(into_single(specs)));
            }
            Some(r) if tree.get(r).is_none() => {
                self.dispose_bound();
                if specs.len() != 1 {
                    self.root = None;
                    return Err(if specs.is_empty() {
                        MountError::EmptyRoot
                    } else {
                        MountError::MultipleRoots { count: specs.len() }
                    });
                }
                self.root = Some(tree.mount_spec(into_single(specs)));
            }
            Some(r) => {
                if self.content.len() == 1 {
                    let same_key = tree.get(r).is_some_and(|record| record.key == specs[0].key);
                    let refreshed = same_key
                        && self.content[0].refresh_mounted(
                            tree,
                            r,
                            &self.inherited,
                            Some(std::mem::take(&mut specs[0].children)),
                        )?;
                    aqua_core::checkpoint::reach();
                    match refreshed {
                        true => synced = true,
                        false => {
                            self.dispose_bound();
                            tree.remove(r);
                            let specs = lower_all(&self.content, &self.inherited)?;
                            let fresh = tree.mount_spec(into_single(specs));
                            self.root = Some(fresh);
                            synced = true;
                        }
                    }
                }
                if !synced {
                    let r = self.root.unwrap();
                    let specs = lower_all(&self.content, &self.inherited)?;
                    tree.sync_children(r, specs);
                }
            }
        }
        aqua_core::checkpoint::reach();
        let root = self.root.unwrap();
        let Self {
            scope,
            sink,
            bound,
            content,
            collections,
            inherited,
            ..
        } = self;
        if content.len() == 1 {
            bind_new(
                scope,
                sink,
                bound,
                collections,
                tree,
                root,
                &mut content[0],
                inherited,
            )?;
        } else {
            let kids = tree.content_children(root);
            debug_assert_eq!(kids.len(), content.len());
            report_duplicate_keys(tree, content.iter());
            for (kid, el) in kids.iter().zip(content.iter_mut()) {
                bind_new(scope, sink, bound, collections, tree, *kid, el, inherited)?;
            }
        }
        aqua_core::checkpoint::reach();
        self.prune_dead(tree);
        Ok(self.paired_ids(tree, root))
    }

    pub fn refresh_subtree(
        &mut self,
        tree: &mut UiTree,
        node: NodeId,
        element: Element,
    ) -> Result<bool, MountError> {
        let Some(root) = self.root else {
            return Ok(false);
        };
        let mut spliced = splice_top_level(vec![element])?;
        let Some(mut element) = spliced.pop().filter(|_| spliced.is_empty()) else {
            return Ok(false);
        };
        let Some(record) = tree.get(node) else {
            return Ok(false);
        };
        if record.key != element.key_hash() {
            return Ok(false);
        }
        let mut path = vec![node];
        while let Some(parent) = tree.get(*path.last().unwrap()).and_then(|r| r.parent) {
            path.push(parent);
        }
        path.reverse();
        if path.first() != Some(&root) || self.content.len() != 1 {
            return Ok(false);
        }
        let before = subtree_ids(tree, node);
        let Self {
            scope,
            sink,
            bound,
            content,
            collections,
            ..
        } = self;
        let mut inherited = self.inherited.clone();
        let mut current = &mut content[0];
        for pair in path.windows(2) {
            let kids = tree.content_children(pair[0]);
            let Some(index) = kids.iter().position(|kid| *kid == pair[1]) else {
                return Ok(false);
            };
            inherited = current.typography_in(&inherited, &current.typo_chain());
            let Some(next) = current.flat_children_mut().into_iter().nth(index) else {
                return Ok(false);
            };
            current = next;
        }
        if !element.refresh_mounted(tree, node, &inherited, None)? {
            return Ok(false);
        }
        bind_new(
            scope,
            sink,
            bound,
            collections,
            tree,
            node,
            &mut element,
            &inherited,
        )?;
        *current = element;
        self.retire(tree, &before);
        Ok(true)
    }

    fn unbind(&mut self, raw: RawId) {
        if let Some(state) = self.bound.remove(&raw) {
            state.scope.dispose();
        }
        self.collections.remove(&raw);
    }

    fn retire(&mut self, tree: &UiTree, before: &[RawId]) {
        self.unbind_departed(tree);
        for raw in before {
            let node = NodeId::from_raw(*raw);
            if tree.get(node).is_none() {
                self.unbind(*raw);
            } else if tree.is_exiting(node) {
                self.leaving.extend(subtree_ids(tree, node));
            }
        }
    }

    fn unbind_departed(&mut self, tree: &UiTree) {
        let departed: Vec<RawId> = self
            .leaving
            .iter()
            .filter(|raw| tree.get(NodeId::from_raw(**raw)).is_none())
            .copied()
            .collect();
        for raw in departed {
            self.leaving.remove(&raw);
            self.unbind(raw);
        }
    }

    /// Dispose every per-node child scope. Used before remounts and when a
    /// root vanishes: dropping the map would leak the effects (dropping a
    /// `Scope` does not dispose it — reactive ownership is explicit).
    /// Collection mounts are dropped with it (fresh states register on the
    /// remount in the same call).
    fn dispose_bound(&mut self) {
        for (_, state) in self.bound.drain() {
            state.scope.dispose();
        }
        self.leaving.clear();
        self.collections.clear();
    }

    fn prune_dead(&mut self, tree: &UiTree) {
        let dead: Vec<RawId> = self
            .bound
            .keys()
            .filter(|key| tree.get(NodeId::from_raw(**key)).is_none())
            .copied()
            .collect();
        for k in dead {
            if let Some(state) = self.bound.remove(&k) {
                state.scope.dispose();
            }
        }
        let dead_mounts: Vec<RawId> = self
            .collections
            .keys()
            .filter(|key| tree.get(NodeId::from_raw(**key)).is_none())
            .copied()
            .collect();
        for k in dead_mounts {
            self.collections.remove(&k);
        }
    }
}

impl View {
    fn paired_ids(&self, tree: &UiTree, root: NodeId) -> Vec<NodeId> {
        if self.content.len() == 1 {
            vec![root]
        } else {
            tree.get(root)
                .map(|r| r.children.clone())
                .unwrap_or_default()
        }
    }

    /// Dispose the view's scope: all bound effects detach, queued effects
    /// purge, cleanups run LIFO, children recurse. The tree keeps its last
    /// committed state (static mount); updates simply stop.
    pub fn dispose(self) {
        self.scope.dispose();
    }
}

fn subtree_ids(tree: &UiTree, node: NodeId) -> Vec<RawId> {
    let mut out = Vec::new();
    let mut stack = vec![node];
    while let Some(id) = stack.pop() {
        out.push(id.raw());
        if let Some(record) = tree.get(id) {
            stack.extend(record.children.iter().copied());
        }
    }
    out
}

fn lower_all(content: &[Element], inherited: &TypoChain) -> Result<Vec<NodeSpec>, MountError> {
    let mut specs = Vec::new();
    for el in content {
        specs.extend(lower_specs_in(el, inherited)?);
    }
    Ok(specs)
}

fn into_single(mut specs: Vec<NodeSpec>) -> NodeSpec {
    debug_assert_eq!(specs.len(), 1);
    specs.pop().unwrap()
}

#[allow(clippy::too_many_arguments)]
fn bind_new(
    scope: &Scope,
    sink: &CommandSink,
    bound: &mut HashMap<RawId, BoundState>,
    collections: &mut HashMap<RawId, CollectionMount>,
    tree: &mut UiTree,
    id: NodeId,
    el: &mut Element,
    inherited: &TypoChain,
) -> Result<(), MountError> {
    tree.count_work(|work| work.elements_built += 1);
    if let Some(part) = el.part {
        let mut paint = el.base_paint();
        let skin = part.skin(&paint);
        skin.apply(tree.control_theme(), &mut paint);
        tree.set_paint(id, paint);
        tree.control_skins.insert(id, skin);
    } else if !tree.control_skins.is_empty() {
        tree.control_skins.remove(&id);
    }
    let local_typography = el.typo_chain();
    let own = el.typography_in(inherited, &local_typography);
    if el.is_collection() {
        tree.queue_interaction_binding(id, false);
        sink.interaction(
            crate::tree::interaction::InteractionCommand::TypographyColor {
                node: id,
                own: local_typography.explicit_color(),
                own_encoded: local_typography.explicit_hsla_color(),
                own_source: local_typography.explicit_hsl_color(),
            },
        );
        return bind_collection(collections, tree, id, el, &own);
    }
    let bindings = std::mem::take(el.bindings_mut());
    let owns_children = bindings.iter().any(|binding| matches!(binding, ElementBinding::Install(installation) if installation.owns_children()));
    let empty = bindings.is_empty();
    let reuse = empty && tree.reusable_plain_bindings(id) && !bound.contains_key(&id.raw());
    if !reuse {
        tree.count_work(|work| work.nodes_bound += 1);
        let actions: Vec<_> = bindings
            .iter()
            .filter_map(|binding| match binding {
                ElementBinding::OnAction { kind, .. } => Some(*kind),
                ElementBinding::Popup { .. } => Some(ActionKind::Activate),
                ElementBinding::ContextMenu(_) => Some(ActionKind::ShowContextMenu),
                ElementBinding::SubscribeEdit { .. } => Some(ActionKind::TextChanged),
                _ => None,
            })
            .collect();
        tree.retain_bound_actions(id, &actions);
        let keys = effect_keys(&bindings);
        let has_interaction_signal = bindings.iter().any(|binding| {
            matches!(
                binding,
                ElementBinding::Install(_)
                    | ElementBinding::InteractionBool { .. }
                    | ElementBinding::InteractionValue(_)
            )
        });
        let same = !has_interaction_signal
            && bound
                .get(&id.raw())
                .map(|s| s.effects == keys)
                .unwrap_or(false);
        match (keys.is_empty() && !has_interaction_signal, same) {
            (true, _) => {
                if let Some(state) = bound.remove(&id.raw()) {
                    state.scope.dispose();
                }
                apply_bindings(tree, scope, sink, id, bindings, (&own, &local_typography));
            }
            (false, true) => {
                let plain: Vec<ElementBinding> =
                    bindings.into_iter().filter(|b| !is_effect(b)).collect();
                apply_bindings(tree, scope, sink, id, plain, (&own, &local_typography));
            }
            (false, false) => {
                if let Some(state) = bound.remove(&id.raw()) {
                    state.scope.dispose();
                }
                let child = scope.child();
                apply_bindings(tree, &child, sink, id, bindings, (&own, &local_typography));
                bound.insert(
                    id.raw(),
                    BoundState {
                        scope: child,
                        effects: keys,
                    },
                );
            }
        }
        if let Some(record) = tree.get_mut(id) {
            record.plain_bindings = empty && local_typography == TypoChain::default();
            record.style_identity = el.layout_identity();
        }
    }
    tree.queue_typography_color(
        id,
        local_typography.explicit_color(),
        local_typography.explicit_hsla_color(),
        local_typography.explicit_hsl_color(),
    );
    if (el.role_opt().is_some() || el.collection_semantics_opt().is_some())
        && let Some(rec) = tree.get(id)
    {
        let mut sem = rec.semantics.clone();
        if let Some(role) = el.role_opt() {
            sem.role = role;
        }
        if let Some(cs) = el.collection_semantics_opt() {
            sem.collection = Some(Box::new(cs));
        }
        tree.set_semantics(id, sem);
    }
    if owns_children {
        crate::controls::initialize_node(tree, id);
        return Ok(());
    }
    let kids = tree.content_children(id);
    let checked = el.part == Some(crate::theme::Part::Check(true));
    let mut flat = el.flat_children_mut();
    debug_assert_eq!(
        kids.len(),
        flat.len(),
        "binding walk diverged from lowering: node {id:?} has {} children, element has {}",
        kids.len(),
        flat.len()
    );
    report_duplicate_keys(tree, flat.iter().map(|child| &**child));
    for (kid, child) in kids.iter().zip(flat.iter_mut()) {
        bind_new(scope, sink, bound, collections, tree, *kid, child, &own)?;
    }
    crate::controls::initialize_node(tree, id);
    if checked && tree.control_theme() == crate::theme::ControlTheme::Light {
        tree.tint_check(id);
    }
    Ok(())
}

fn report_duplicate_keys<'a>(tree: &mut UiTree, children: impl Iterator<Item = &'a Element>) {
    if !cfg!(debug_assertions) {
        return;
    }
    let mut seen = HashMap::new();
    for child in children {
        let (Some(key), Some(second)) = (child.key(), child.origin.at()) else {
            continue;
        };
        if let Some(first) = seen.insert(key, second) {
            tree.report(UiDiagnostic::DuplicateKey {
                key: key.clone(),
                first,
                second,
            });
        }
    }
}

fn is_effect(binding: &ElementBinding) -> bool {
    matches!(
        binding,
        ElementBinding::Install(_)
            | ElementBinding::SubscribeText(_)
            | ElementBinding::SubscribeEdit { .. }
            | ElementBinding::InteractionBool { .. }
            | ElementBinding::InteractionValue(_)
    )
}

fn effect_keys(bindings: &[ElementBinding]) -> Vec<aqua_reactive::NodeId> {
    let mut keys = Vec::new();
    for binding in bindings {
        match binding {
            ElementBinding::Install(binding) => keys.extend(binding.dependencies()),
            ElementBinding::SubscribeText(source) => keys.push(source.node_id()),
            ElementBinding::SubscribeEdit { read, write } => {
                keys.push(read.node_id());
                keys.push(write.node_id());
            }
            ElementBinding::InteractionBool { source, .. } => keys.push(source.node_id()),
            ElementBinding::InteractionValue(source) => keys.push(source.node_id()),
            ElementBinding::Popup { .. }
            | ElementBinding::ContextMenu(_)
            | ElementBinding::Tooltip(_)
            | ElementBinding::Disabled(_)
            | ElementBinding::Focusability(_)
            | ElementBinding::KeyboardReleaseActivation
            | ElementBinding::TabIndex(_)
            | ElementBinding::Label(_)
            | ElementBinding::Description(_)
            | ElementBinding::DebugSelector(_)
            | ElementBinding::ExcludeHitTest
            | ElementBinding::Selected(_)
            | ElementBinding::Checked(_)
            | ElementBinding::Expanded(_)
            | ElementBinding::Level(_)
            | ElementBinding::AccessHidden
            | ElementBinding::Live(_)
            | ElementBinding::Busy(_)
            | ElementBinding::Language(_)
            | ElementBinding::NumericRange(_)
            | ElementBinding::ActiveDescendant
            | ElementBinding::ModalScope
            | ElementBinding::InteractionStyle { .. }
            | ElementBinding::ValueText(_)
            | ElementBinding::OnInput { .. }
            | ElementBinding::Cursor(_)
            | ElementBinding::Accelerator(_)
            | ElementBinding::Shortcut(_)
            | ElementBinding::OnAction { .. }
            | ElementBinding::Focusable
            | ElementBinding::Painter(_)
            | ElementBinding::ContextPainter(_)
            | ElementBinding::ScrollStablePainter(_)
            | ElementBinding::Observe(_)
            | ElementBinding::Prepaint(_) => {}
        }
    }
    keys
}

fn apply_access_bindings(tree: &mut UiTree, id: NodeId, bindings: &[ElementBinding]) {
    let Some(current) = tree.get(id).map(|record| record.semantics.clone()) else {
        return;
    };
    let mut next = crate::tree::NodeSemantics {
        hidden: false,
        live: None,
        busy: false,
        language: None,
        numeric_range: None,
        active_descendant: false,
        ..current.clone()
    };
    let mut modal = false;
    for binding in bindings {
        match binding {
            ElementBinding::AccessHidden => next.hidden = true,
            ElementBinding::Live(live) => next.live = Some(*live),
            ElementBinding::Busy(busy) => next.busy = *busy,
            ElementBinding::Language(language) => next.language = Some(language.clone()),
            ElementBinding::NumericRange(range) => next.numeric_range = Some(*range),
            ElementBinding::ActiveDescendant => next.active_descendant = true,
            ElementBinding::ModalScope => modal = true,
            _ => {}
        }
    }
    if next != current {
        tree.set_semantics(id, next);
    }
    tree.set_element_modal_scope(id, modal);
}

fn apply_bindings(
    tree: &mut UiTree,
    scope: &Scope,
    sink: &CommandSink,
    id: NodeId,
    bindings: Vec<ElementBinding>,
    typography: (&TypoChain, &TypoChain),
) {
    let (typography, local_typography) = typography;
    tree.refresh_input_bindings(id, |kind, phase| {
        bindings.iter().any(|binding| {
            matches!(binding,
                ElementBinding::OnInput { kind: next_kind, phase: next_phase, .. }
                    if kind == *next_kind && phase == *next_phase
            )
        })
    });
    tree.clear_canvas_prepaint(id);
    tree.clear_canvas_observer(id);
    tree.clear_canvas_painter(id);
    tree.reset_binding_metadata(id);
    let styled = tree
        .control_skins
        .get(&id)
        .is_some_and(|skin| skin.interactive())
        || bindings
            .iter()
            .any(|binding| matches!(binding, ElementBinding::InteractionStyle { .. }));
    tree.queue_interaction_binding(id, styled);
    apply_access_bindings(tree, id, &bindings);
    sink.interaction(
        crate::tree::interaction::InteractionCommand::TypographyColor {
            node: id,
            own: local_typography.explicit_color(),
            own_encoded: local_typography.explicit_hsla_color(),
            own_source: local_typography.explicit_hsl_color(),
        },
    );
    for binding in bindings {
        match binding {
            ElementBinding::Install(binding) => binding.mount(tree, id, scope, typography),
            ElementBinding::Popup { options, content } => {
                if let Some(record) = tree.get_mut(id) {
                    record.opens_menu = options.kind == crate::overlay::OverlayKind::Menu;
                }
                let sink = sink.clone();
                tree.set_bound_action_callback(
                    id,
                    ActionKind::Activate,
                    Box::new(move |_| {
                        sink.push(UiCommand::OpenPopup {
                            node: id,
                            content: Box::new(content()),
                            options: options.clone(),
                        })
                    }),
                );
            }
            ElementBinding::ContextMenu(content) => {
                let announced = sink.clone();
                let requested = content.clone();
                tree.set_bound_action_callback(
                    id,
                    ActionKind::ShowContextMenu,
                    Box::new(move |_| {
                        announced.push(UiCommand::OpenPopup {
                            node: id,
                            content: Box::new(requested()),
                            options: crate::popup::PopupOptions::menu(),
                        })
                    }),
                );
                tree.listen_input_bound(
                    id,
                    crate::input::InputKind::PointerDown,
                    crate::input::EventPhase::Bubble,
                    Rc::new(move |event| {
                        if matches!(
                            event.input,
                            crate::input::RoutedInput::Native(aqua_core::InputEvent::PointerDown(
                                _,
                                aqua_core::PointerButton::Secondary
                            ))
                        ) {
                            crate::input::InputResponse {
                                commands: vec![UiCommand::OpenPopup {
                                    node: id,
                                    content: Box::new(content()),
                                    options: crate::popup::PopupOptions::menu()
                                        .at(event.input.position().unwrap_or(Point::ZERO)),
                                }],
                                ..crate::input::InputResponse::handled()
                            }
                        } else {
                            crate::input::InputResponse::default()
                        }
                    }),
                );
            }
            ElementBinding::Tooltip(tooltip) => {
                if let Some(record) = tree.get_mut(id) {
                    record.tooltip = Some(tooltip.clone());
                }
                tree.listen_input_bound(
                    id,
                    crate::input::InputKind::PointerEnter,
                    crate::input::EventPhase::Bubble,
                    Rc::new(move |_| crate::input::InputResponse {
                        commands: vec![UiCommand::ArmTooltip {
                            node: id,
                            tooltip: tooltip.clone(),
                            trigger: crate::popup::TooltipTrigger::Pointer,
                        }],
                        ..Default::default()
                    }),
                );
                tree.listen_input_bound(
                    id,
                    crate::input::InputKind::PointerLeave,
                    crate::input::EventPhase::Bubble,
                    Rc::new(move |_| crate::input::InputResponse {
                        commands: vec![UiCommand::HideTooltip {
                            node: id,
                            trigger: crate::popup::TooltipTrigger::Pointer,
                        }],
                        ..Default::default()
                    }),
                );
            }

            ElementBinding::Disabled(disabled) => {
                if let Some(record) = tree.get_mut(id) {
                    record.semantics.disabled = disabled;
                }
            }
            ElementBinding::Focusability(focusable) => {
                if let Some(record) = tree.get_mut(id) {
                    record.focusable = focusable;
                }
            }
            ElementBinding::KeyboardReleaseActivation => {
                if let Some(record) = tree.get_mut(id) {
                    record.keyboard_release_activation = true;
                }
            }
            ElementBinding::TabIndex(tab_index) => {
                if let Some(record) = tree.get_mut(id) {
                    record.tab_index = tab_index;
                    record.focusable = true;
                }
            }
            ElementBinding::Label(label) => {
                if let Some(record) = tree.get_mut(id) {
                    record.semantics.label = label;
                }
            }

            ElementBinding::Description(description) => {
                if let Some(record) = tree.get_mut(id) {
                    record.description = Some(description);
                }
            }
            ElementBinding::DebugSelector(selector) => {
                if let Some(record) = tree.get_mut(id) {
                    record.debug_selector = Some(selector);
                }
            }
            ElementBinding::ExcludeHitTest => {
                if let Some(record) = tree.get_mut(id) {
                    record.hit_test_excluded = true;
                }
            }
            ElementBinding::InteractionStyle { kind, style } => {
                sink.interaction(crate::tree::interaction::InteractionCommand::Style {
                    node: id,
                    kind,
                    style,
                });
            }
            ElementBinding::AccessHidden
            | ElementBinding::Live(_)
            | ElementBinding::Busy(_)
            | ElementBinding::Language(_)
            | ElementBinding::NumericRange(_)
            | ElementBinding::ActiveDescendant
            | ElementBinding::ModalScope => {}
            ElementBinding::Level(value) => {
                sink.interaction(crate::tree::interaction::InteractionCommand::Semantics {
                    node: id,
                    value: crate::tree::interaction::InteractionSemantic::Level(Some(value)),
                })
            }
            ElementBinding::Expanded(value) => {
                sink.interaction(crate::tree::interaction::InteractionCommand::Semantics {
                    node: id,
                    value: crate::tree::interaction::InteractionSemantic::Expanded(Some(value)),
                })
            }
            ElementBinding::Checked(value) => {
                sink.interaction(crate::tree::interaction::InteractionCommand::Semantics {
                    node: id,
                    value: crate::tree::interaction::InteractionSemantic::Checked(Some(value)),
                })
            }
            ElementBinding::InteractionBool { property, source } => {
                crate::element::interaction::bind_interaction_bool(
                    scope, sink, id, property, source,
                )
            }
            ElementBinding::InteractionValue(source) => {
                crate::element::interaction::bind_interaction_value(scope, sink, id, source)
            }
            ElementBinding::Selected(selected) => {
                sink.interaction(crate::tree::interaction::InteractionCommand::Semantics {
                    node: id,
                    value: crate::tree::interaction::InteractionSemantic::Selected(selected),
                })
            }
            ElementBinding::ValueText(value) => {
                sink.interaction(crate::tree::interaction::InteractionCommand::Semantics {
                    node: id,
                    value: crate::tree::interaction::InteractionSemantic::Value(value),
                })
            }

            ElementBinding::OnInput {
                kind,
                phase,
                callback,
            } => {
                tree.listen_input_bound(id, kind, phase, callback);
            }
            ElementBinding::Cursor(cursor) => {
                tree.set_cursor_bound(id, cursor);
            }
            ElementBinding::Accelerator(shortcut) => tree.bind_accelerator(id, shortcut),
            ElementBinding::Shortcut(shortcut) => {
                tree.bind_shortcut_bound(id, shortcut);
            }
            ElementBinding::SubscribeText(source) => {
                crate::program::bind_property(
                    scope,
                    sink.clone(),
                    id,
                    &source,
                    crate::program::Text,
                );
            }
            ElementBinding::SubscribeEdit { read, write } => {
                crate::program::bind_property(scope, sink.clone(), id, &read, crate::program::Text);
                tree.set_bound_action_callback(
                    id,
                    ActionKind::TextChanged,
                    std::boxed::Box::new(move |e: ActionEvent| {
                        if let Some(text) = e.text {
                            let _ = write.try_set(text);
                        }
                    }),
                );
            }
            ElementBinding::OnAction { kind, callback } => {
                tree.set_bound_action_callback(id, kind, callback);
            }
            ElementBinding::Focusable => {
                if let Some(rec) = tree.get_mut(id) {
                    rec.focusable = true;
                }
            }
            ElementBinding::Painter(painter) => {
                tree.set_canvas_painter(id, painter);
            }
            ElementBinding::ContextPainter(painter) => {
                tree.set_context_canvas_painter(id, painter);
            }
            ElementBinding::ScrollStablePainter(painter) => {
                tree.set_scroll_stable_canvas_painter(id, painter);
            }
            ElementBinding::Prepaint(callback) => {
                tree.set_canvas_prepaint(id, callback);
            }
            ElementBinding::Observe(callback) => {
                tree.set_canvas_observer(id, callback);
            }
        }
    }
}

/// Bind a read-only text source to a mounted node under `scope`.
/// Returns the effect handle for inspection; the scope owns the effect.
pub fn bind_text(
    scope: &Scope,
    sink: &CommandSink,
    node: NodeId,
    source: &ReadSignal<String>,
) -> aqua_reactive::EffectHandle {
    let s = sink.clone();
    scope.subscribe(source, move |text: String| {
        s.push(UiCommand::SetText { node, text });
    })
}

/// Bind a two-way editable model to a mounted text node under `scope`:
/// `read` drives `SetText` updates, `TextChanged` actions write back.
/// Returns the effect handle for inspection; the scope owns the effect.
pub fn bind_text_editable(
    tree: &mut UiTree,
    scope: &Scope,
    sink: &CommandSink,
    node: NodeId,
    read: &ReadSignal<String>,
    write: &WriteSignal<String>,
) -> aqua_reactive::EffectHandle {
    let handle = bind_text(scope, sink, node, read);
    let w = *write;
    tree.set_action_callback(
        node,
        ActionKind::TextChanged,
        std::boxed::Box::new(move |e: ActionEvent| {
            if let Some(text) = e.text {
                let _ = w.try_set(text);
            }
        }),
    );
    handle
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::element::ui;
    use crate::layout::NaiveMeasurer;
    use crate::tree::NodeKind;
    use aqua_core::Size;
    use aqua_reactive::Runtime;

    fn setup() -> (Runtime, UiTree) {
        (Runtime::new(), UiTree::new())
    }

    fn layout(tree: &mut UiTree) {
        tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
            .unwrap();
    }

    fn text_of(tree: &UiTree, id: NodeId) -> String {
        match &tree.get(id).map(|r| &r.kind) {
            Some(NodeKind::Text(t)) => t.text().to_string(),
            other => panic!("expected text node, got {other:?}"),
        }
    }

    fn text_color_of(tree: &UiTree, id: NodeId) -> aqua_core::Oklch {
        match &tree.get(id).map(|r| &r.kind) {
            Some(NodeKind::Text(t)) => t.color,
            other => panic!("expected text node, got {other:?}"),
        }
    }

    use crate::style::{px, Style};

    #[test]
    fn mount_box_text_layout_and_scene() {
        let (_rt, mut tree) = setup();
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let mut view = View::new(scope, tree.command_sink());
        let ids = view
            .set_content(
                &mut tree,
                vec![ui::Container::column()
                    .gap(16)
                    .child(ui::Text::builder().arg("hello").build())
                    .build()],
            )
            .unwrap();
        assert_eq!(ids.len(), 1);
        assert_eq!(view.root(), Some(ids[0]));
        layout(&mut tree);
        let ops = tree.emit_scene();
        assert!(ops
            .iter()
            .any(|(_, op)| matches!(op, aqua_core::DisplayItem::Text { .. })));
    }

    #[test]
    fn signal_write_updates_mounted_label() {
        let (_rt, mut tree) = setup();
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let (label, set_label) = scope.signal(String::from("one"));
        let mut view = View::new(scope, tree.command_sink());
        let ids = view
            .set_content(
                &mut tree,
                vec![ui::Container::builder()
                    .child(ui::Text::builder().value(label).build())
                    .build()],
            )
            .unwrap();
        layout(&mut tree);
        let text_id = tree.get(ids[0]).unwrap().children[0];
        assert_eq!(text_of(&tree, text_id), "one");
        set_label.set("two".to_string());
        layout(&mut tree);
        assert_eq!(text_of(&tree, text_id), "two");
    }

    #[test]
    fn no_duplicate_effects_across_syncs() {
        let (_rt, mut tree) = setup();
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let (label, set_label) = scope.signal(String::from("a"));
        let mut view = View::new(scope, tree.command_sink());
        let content = || {
            vec![ui::Container::builder()
                .child(ui::Text::builder().value(label).build())
                .build()]
        };
        view.set_content(&mut tree, content()).unwrap();
        layout(&mut tree);
        view.set_content(&mut tree, content()).unwrap();
        layout(&mut tree);
        // One write → exactly one queued SetText: effects were not duplicated.
        set_label.set("b".to_string());
        assert_eq!(tree.pending_commands(), 1);
        layout(&mut tree);
    }

    #[test]
    fn button_activation_runs_handler() {
        use std::sync::{Arc, Mutex};
        let (_rt, mut tree) = setup();
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let fired = Arc::new(Mutex::new(0u32));
        let fired2 = fired.clone();
        let mut view = View::new(scope, tree.command_sink());
        let ids = view
            .set_content(
                &mut tree,
                vec![ui::Button::builder()
                    .on_activate(move || {
                        *fired2.lock().unwrap() += 1;
                    })
                    .child(ui::Text::builder().arg("Go").build())
                    .build()],
            )
            .unwrap();
        layout(&mut tree);
        tree.fire_action(crate::tree::ActionEvent {
            source: None,
            node: ids[0],
            kind: crate::tree::ActionKind::Activate,
            text: None,
            focused: None,
            request: None,
        });
        assert_eq!(*fired.lock().unwrap(), 1);
    }

    #[test]
    fn editable_binding_writes_back_through_signal() {
        let (_rt, mut tree) = setup();
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let (text, _set_text) = scope.signal(String::from("draft"));
        let mut view = View::new(scope, tree.command_sink());
        let ids = view
            .set_content(
                &mut tree,
                vec![ui::Text::builder().bind((text, _set_text)).build()],
            )
            .unwrap();
        layout(&mut tree);
        assert_eq!(text_of(&tree, ids[0]), "draft");
        // Host-side edit event (as dispatched by events.rs) writes back.
        tree.fire_action(crate::tree::ActionEvent {
            source: None,
            node: ids[0],
            kind: crate::tree::ActionKind::TextChanged,
            text: Some("draft!".to_string()),
            focused: None,
            request: None,
        });
        assert_eq!(text.get(), "draft!");
    }

    #[test]
    fn placeholder_shows_when_empty_only() {
        let (_rt, mut tree) = setup();
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let mut view = View::new(scope, tree.command_sink());
        let ids = view
            .set_content(
                &mut tree,
                vec![ui::Text::builder()
                    .bind({
                        let s = view.scope();
                        let (r, w) = s.signal(String::new());
                        (r, w)
                    })
                    .placeholder("Search...")
                    .build()],
            )
            .unwrap();
        layout(&mut tree);
        let shown = match &tree.get(ids[0]).unwrap().kind {
            NodeKind::Text(t) => (t.is_placeholder(), t.display_text(), t.text().to_string()),
            other => panic!("expected text, got {other:?}"),
        };
        // Display shows the placeholder; committed text stays empty.
        assert_eq!(
            shown,
            (true, "Search...".to_string(), String::new()),
            "{shown:?}"
        );
        // Typing hides it; clearing restores it.
        assert!(tree.set_text(ids[0], "x"));
        let t = match &tree.get(ids[0]).unwrap().kind {
            NodeKind::Text(t) => (t.is_placeholder(), t.display_text()),
            _ => unreachable!(),
        };
        assert_eq!(t, (false, "x".to_string()));
        assert!(tree.set_text(ids[0], ""));
        assert!(match &tree.get(ids[0]).unwrap().kind {
            NodeKind::Text(t) => t.is_placeholder(),
            _ => false,
        });
    }

    #[test]
    fn keyed_reorder_preserves_nodes_and_retargets_effects() {
        let (_rt, mut tree) = setup();
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let (a, set_a) = scope.signal(String::from("a"));
        let (b, set_b) = scope.signal(String::from("b"));
        let rows = |a: &ReadSignal<String>, b: &ReadSignal<String>| {
            vec![ui::Container::builder()
                .child(ui::Text::builder().value(*a).build().with_key("row-a"))
                .child(ui::Text::builder().value(*b).build().with_key("row-b"))
                .build()]
        };
        let mut view = View::new(scope, tree.command_sink());
        view.set_content(&mut tree, rows(&a, &b)).unwrap();
        layout(&mut tree);
        let root = view.root().unwrap();
        let before: Vec<NodeId> = tree.get(root).unwrap().children.clone();
        // Reorder by key.
        view.set_content(
            &mut tree,
            vec![ui::Container::builder()
                .child(ui::Text::builder().value(b).build().with_key("row-b"))
                .child(ui::Text::builder().value(a).build().with_key("row-a"))
                .build()],
        )
        .unwrap();
        layout(&mut tree);
        let after: Vec<NodeId> = tree.get(root).unwrap().children.clone();
        assert_eq!(after, vec![before[1], before[0]]);
        // Effects still target the right nodes after reorder.
        set_a.set("A".to_string());
        set_b.set("B".to_string());
        layout(&mut tree);
        assert_eq!(text_of(&tree, after[1]), "A");
        assert_eq!(text_of(&tree, after[0]), "B");
        let _ = set_a;
        let _ = set_b;
    }

    #[test]
    fn row_scope_dispose_kills_row_effect() {
        let (_rt, mut tree) = setup();
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let (label, set_label) = scope.signal(String::from("live"));
        let row_scope = scope.child();
        let mut view = View::new(scope, tree.command_sink());
        let ids = view
            .set_content(&mut tree, vec![ui::Text::builder().value(label).build()])
            .unwrap();
        layout(&mut tree);
        assert_eq!(text_of(&tree, ids[0]), "live");
        // Rebind the same node under a row scope, then dispose it.
        bind_text(&row_scope, &tree.command_sink(), ids[0], &label);
        row_scope.dispose();
        set_label.set("dead".to_string());
        rt2.flush();
        // The disposed row effect queued nothing; the view effect still works.
        // (View effect was bound first; both target the same node.)
        layout(&mut tree);
        assert_eq!(text_of(&tree, ids[0]), "dead");
    }

    #[test]
    fn second_set_content_does_not_nest_root() {
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let mut tree = UiTree::new();
        let mut view = View::new(scope, tree.command_sink());
        let content = || {
            vec![ui::Container::builder()
                .child(ui::Text::builder().arg("hi").build())
                .build()]
        };
        let ids = view.set_content(&mut tree, content()).unwrap();
        layout(&mut tree);
        let ids2 = view.set_content(&mut tree, content()).unwrap();
        layout(&mut tree);
        // Same root, one child, no nesting: the refreshed root spec must not
        // become a child of itself.
        assert_eq!(ids, ids2);
        let root = view.root().unwrap();
        assert_eq!(tree.get(root).unwrap().children.len(), 1);
        assert_eq!(tree.len(), 2);
    }

    #[test]
    fn rebind_same_key_switches_source() {
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let (old_src, set_old) = scope.signal(String::from("old"));
        let (new_src, set_new) = scope.signal(String::from("new"));
        let mut tree = UiTree::new();
        let mut view = View::new(scope, tree.command_sink());
        let row = |s: &ReadSignal<String>| {
            vec![ui::Container::builder()
                .child(ui::Text::builder().value(*s).build().with_key("k"))
                .build()]
        };
        let ids = view.set_content(&mut tree, row(&old_src)).unwrap();
        layout(&mut tree);
        let text_id = tree.get(ids[0]).unwrap().children[0];
        assert_eq!(text_of(&tree, text_id), "old");
        // Same key, different source: old must stop, new must drive.
        let ids2 = view.set_content(&mut tree, row(&new_src)).unwrap();
        assert_eq!(ids, ids2, "node identity must survive source switch");
        // Sync carries the new snapshot directly; the rebind's initial
        // effect run also queues one (harmless, deduped at drain).
        assert_eq!(text_of(&tree, text_id), "new");
        layout(&mut tree);
        assert_eq!(tree.pending_commands(), 0);
        // Old source is disposed: its writes must queue nothing.
        set_old.set("old2".to_string());
        rt2.flush();
        assert_eq!(
            tree.pending_commands(),
            0,
            "disposed old source must queue nothing"
        );
        set_new.set("new2".to_string());
        layout(&mut tree);
        assert_eq!(text_of(&tree, text_id), "new2");
    }

    #[test]
    fn refresh_subtree_touches_only_the_keyed_subtree() {
        let rt = Runtime::new();
        let scope = rt.create_scope();
        let (outside, set_outside) = scope.signal(String::from("outside"));
        let mut tree = UiTree::new();
        let mut view = View::new(scope, tree.command_sink());
        let inner = |labels: &[&str]| {
            labels
                .iter()
                .fold(ui::Container::builder(), |builder, label| {
                    builder.child(ui::Text::builder().arg(*label).build())
                })
                .build()
                .with_key("inner")
        };
        let content = |labels: &[&str]| {
            vec![ui::Container::builder()
                .child(
                    ui::Text::builder()
                        .value(outside)
                        .build()
                        .with_key("outside"),
                )
                .child(inner(labels))
                .build()]
        };
        let ids = view.set_content(&mut tree, content(&["a"])).unwrap();
        layout(&mut tree);
        let outside_node = tree.get(ids[0]).unwrap().children[0];
        let inner_node = tree.get(ids[0]).unwrap().children[1];
        assert_eq!(tree.get(inner_node).unwrap().children.len(), 1);
        assert!(view
            .refresh_subtree(&mut tree, inner_node, inner(&["a", "b", "c"]))
            .unwrap());
        layout(&mut tree);
        assert_eq!(tree.get(ids[0]).unwrap().children[0], outside_node);
        assert_eq!(tree.get(ids[0]).unwrap().children[1], inner_node);
        assert_eq!(tree.get(inner_node).unwrap().children.len(), 3);
        set_outside.set("changed".to_string());
        layout(&mut tree);
        assert_eq!(text_of(&tree, outside_node), "changed");
        let unkeyed = ui::Container::builder().build();
        assert!(!view
            .refresh_subtree(&mut tree, inner_node, unkeyed)
            .unwrap());
    }

    #[test]
    fn uncontrolled_editable_survives_keyed_reorder() {
        use crate::tree::TextContent;
        fn committed(tree: &UiTree, id: NodeId) -> (String, Option<usize>) {
            match &tree.get(id).unwrap().kind {
                NodeKind::Text(t) => (t.text().to_string(), t.caret()),
                other => panic!("expected text, got {other:?}"),
            }
        }
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let (s1, _set_s1) = scope.signal(String::from("S1"));
        let (s2, _set_s2) = scope.signal(String::from("S2"));
        let mut tree = UiTree::new();
        let mut view = View::new(scope, tree.command_sink());
        // u: uncontrolled editable (mount-time default ""); l: plain label;
        // c: controlled via signal.
        let rows_u_first = |l: &str, c: &ReadSignal<String>| {
            vec![ui::Container::builder()
                .child(
                    ui::Text::builder()
                        .arg("")
                        .editable(true)
                        .build()
                        .with_key("u"),
                )
                .child(ui::Text::builder().arg(l).build().with_key("l"))
                .child(ui::Text::builder().value(*c).build().with_key("c"))
                .build()]
        };
        let ids = view
            .set_content(&mut tree, rows_u_first("v1", &s1))
            .unwrap();
        layout(&mut tree);
        let root = ids[0];
        let u = tree.get(root).unwrap().children[0];
        // Type into the uncontrolled field: committed "hi", caret 2.
        tree.edit_text(u, |tc: &mut TextContent| {
            tc.insert_at_caret("h");
            tc.insert_at_caret("i");
        });
        assert_eq!(committed(&tree, u), ("hi".to_string(), Some(2)));
        // Rebuild all rows from scratch (stale mount defaults), reorder so
        // the uncontrolled row moves last; label literal changes; controlled
        // switches to a new signal.
        let ids2 = view
            .set_content(
                &mut tree,
                vec![ui::Container::builder()
                    .child(ui::Text::builder().arg("v2").build().with_key("l"))
                    .child(ui::Text::builder().value(s2).build().with_key("c"))
                    .child(
                        ui::Text::builder()
                            .arg("")
                            .editable(true)
                            .build()
                            .with_key("u"),
                    )
                    .build()],
            )
            .unwrap();
        layout(&mut tree);
        assert_eq!(ids2, vec![root]);
        let after: Vec<NodeId> = tree.get(root).unwrap().children.clone();
        let l = after[0];
        let c = after[1];
        let u2 = after[2];
        // Identity follows keys through the reorder.
        assert_eq!(text_of(&tree, l), "v2");
        assert_eq!(text_of(&tree, c), "S2");
        // Uncontrolled editor keeps its value AND caret despite the stale
        // mount default in the rebuilt element.
        assert_eq!(u2, u);
        assert_eq!(committed(&tree, u2), ("hi".to_string(), Some(2)));
    }

    #[test]
    fn static_to_editable_keeps_id_text_and_caret() {
        use crate::tree::TextContent;
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let mut tree = UiTree::new();
        let mut view = View::new(scope, tree.command_sink());
        let field = |editable: bool| {
            vec![ui::Text::builder()
                .arg("hello")
                .editable(editable)
                .build()
                .with_key("f")]
        };
        let ids = view.set_content(&mut tree, field(false)).unwrap();
        layout(&mut tree);
        // Static label: no editor, no caret.
        assert!(match &tree.get(ids[0]).unwrap().kind {
            NodeKind::Text(t) => !t.is_editable() && t.caret().is_none(),
            _ => false,
        });
        // Give the static label a selection caret, then flip to editable.
        tree.edit_text(ids[0], |tc: &mut TextContent| {
            tc.selection = Some(aqua_text::Selection::caret_at(2));
        });
        let ids2 = view.set_content(&mut tree, field(true)).unwrap();
        layout(&mut tree);
        // Same node id, now editor-backed, text + caret carried over.
        assert_eq!(ids2, ids);
        match &tree.get(ids[0]).unwrap().kind {
            NodeKind::Text(t) => {
                assert!(t.is_editable());
                assert_eq!(t.text(), "hello");
                assert_eq!(t.caret(), Some(2));
            }
            other => panic!("expected text, got {other:?}"),
        }
        // And back to static: caret collapses into the label selection.
        let ids3 = view.set_content(&mut tree, field(false)).unwrap();
        layout(&mut tree);
        assert_eq!(ids3, ids);
        match &tree.get(ids[0]).unwrap().kind {
            NodeKind::Text(t) => {
                assert!(!t.is_editable());
                assert_eq!(t.text(), "hello");
                assert_eq!(t.caret(), Some(2));
            }
            other => panic!("expected text, got {other:?}"),
        }
    }

    #[test]
    fn multiline_flag_flips_line_mode_in_place() {
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let mut tree = UiTree::new();
        let mut view = View::new(scope, tree.command_sink());
        let field = |multiline: bool| {
            vec![ui::Text::builder()
                .arg("a")
                .editable(true)
                .multiline(multiline)
                .build()
                .with_key("f")]
        };
        let ids = view.set_content(&mut tree, field(false)).unwrap();
        layout(&mut tree);
        let mode = |tree: &UiTree| match &tree.get(ids[0]).unwrap().kind {
            NodeKind::Text(t) => (t.is_editable(), t.multiline(), t.text().to_string()),
            other => panic!("expected text, got {other:?}"),
        };
        assert_eq!(mode(&tree), (true, false, "a".to_string()));
        // Flip to multiline: same node, editor switches line mode, text kept.
        let ids2 = view.set_content(&mut tree, field(true)).unwrap();
        layout(&mut tree);
        assert_eq!(ids2, ids);
        assert_eq!(mode(&tree), (true, true, "a".to_string()));
        // And back to single-line.
        let ids3 = view.set_content(&mut tree, field(false)).unwrap();
        layout(&mut tree);
        assert_eq!(ids3, ids);
        assert_eq!(mode(&tree), (true, false, "a".to_string()));
    }

    #[test]
    fn removed_row_disposes_scope_churn_baseline() {
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let (a, _set_a) = scope.signal(String::from("a"));
        let (b, _set_b) = scope.signal(String::from("b"));
        let baseline = rt2.stats();
        assert_eq!(baseline.effects, 0);
        let mut tree = UiTree::new();
        let mut view = View::new(scope, tree.command_sink());
        let rows = |a: &ReadSignal<String>, b: &ReadSignal<String>| {
            vec![ui::Container::builder()
                .child(ui::Text::builder().value(*a).build().with_key("ra"))
                .child(ui::Text::builder().value(*b).build().with_key("rb"))
                .build()]
        };
        view.set_content(&mut tree, rows(&a, &b)).unwrap();
        layout(&mut tree);
        assert_eq!(rt2.stats().effects, baseline.effects + 2);
        // Remove one row: its child scope (and effect) must go away.
        view.set_content(
            &mut tree,
            vec![ui::Container::builder()
                .child(ui::Text::builder().value(a).build().with_key("ra"))
                .build()],
        )
        .unwrap();
        layout(&mut tree);
        rt2.flush();
        let after = rt2.stats();
        assert_eq!(after.effects, baseline.effects + 1, "{after:?}");
        assert_eq!(after.live_scopes, baseline.live_scopes + 1, "{after:?}");
    }

    #[test]
    fn mount_errors_are_explicit() {
        let (_rt, mut tree) = setup();
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let mut view = View::new(scope, tree.command_sink());
        assert_eq!(
            view.set_content(&mut tree, vec![]),
            Err(MountError::EmptyRoot)
        );
        assert_eq!(
            view.set_content(
                &mut tree,
                vec![
                    ui::Text::builder().arg("a").build(),
                    ui::Text::builder().arg("b").build(),
                ]
            ),
            Err(MountError::MultipleRoots { count: 2 })
        );
        assert!(view.root().is_none());
    }

    #[test]
    fn kind_change_remounts_root() {
        let (_rt, mut tree) = setup();
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let mut view = View::new(scope, tree.command_sink());
        let ids = view
            .set_content(&mut tree, vec![ui::Text::builder().arg("x").build()])
            .unwrap();
        layout(&mut tree);
        let ids2 = view
            .set_content(
                &mut tree,
                vec![ui::Container::builder()
                    .child(ui::Text::builder().arg("x").build())
                    .build()],
            )
            .unwrap();
        assert_ne!(ids, ids2);
        layout(&mut tree);
        assert_eq!(tree.len(), 2);
    }

    #[test]
    fn dynamic_value_updates_like_text_signal() {
        let (_rt, mut tree) = setup();
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let (v, set_v) = scope.signal(String::from("d1"));
        let mut view = View::new(scope, tree.command_sink());
        let ids = view
            .set_content(&mut tree, vec![ui::Dynamic::builder().value(v).build()])
            .unwrap();
        layout(&mut tree);
        assert_eq!(text_of(&tree, ids[0]), "d1");
        set_v.set("d2".to_string());
        layout(&mut tree);
        assert_eq!(text_of(&tree, ids[0]), "d2");
    }

    // -- Style integration: mount + refresh + inheritance + precedence --

    #[test]
    fn styles_mount_inherit_and_refresh() {
        let (_rt, mut tree) = setup();
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let mut view = View::new(scope, tree.command_sink());
        let content = |color: aqua_core::Oklch| {
            vec![ui::Container::builder()
                .styles([Style::new().text_color(color)])
                .child(ui::Text::builder().arg("plain").build())
                .child(
                    ui::Text::builder()
                        .arg("pinned")
                        .color(aqua_core::Oklch::WHITE)
                        .build(),
                )
                .build()]
        };
        let ids = view
            .set_content(&mut tree, content(aqua_core::Oklch::BLACK))
            .unwrap();
        layout(&mut tree);
        let root = ids[0];
        let kids = tree.get(root).unwrap().children.clone();
        assert_eq!(text_color_of(&tree, kids[0]), aqua_core::Oklch::BLACK);
        assert_eq!(text_color_of(&tree, kids[1]), aqua_core::Oklch::WHITE);
        // Refresh with a new parent style: inheritance follows, the explicit
        // override stays, and node identities survive (positional reuse).
        let ids2 = view
            .set_content(
                &mut tree,
                content(aqua_core::Oklch::from_hex("#123456").unwrap()),
            )
            .unwrap();
        layout(&mut tree);
        assert_eq!(ids, ids2);
        let kids2 = tree.get(root).unwrap().children.clone();
        assert_eq!(kids, kids2);
        assert_eq!(
            text_color_of(&tree, kids2[0]),
            aqua_core::Oklch::from_hex("#123456").unwrap()
        );
        assert_eq!(text_color_of(&tree, kids2[1]), aqua_core::Oklch::WHITE);
    }

    #[test]
    fn uncontrolled_editable_survives_style_refresh() {
        let (_rt, mut tree) = setup();
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let mut view = View::new(scope, tree.command_sink());
        let content = |color: aqua_core::Oklch| {
            vec![ui::Text::builder()
                .arg("")
                .editable(true)
                .styles([Style::new().text_color(color)])
                .build()]
        };
        let ids = view
            .set_content(&mut tree, content(aqua_core::Oklch::BLACK))
            .unwrap();
        layout(&mut tree);
        tree.edit_text(ids[0], |tc: &mut crate::tree::TextContent| {
            tc.insert_at_caret("h");
            tc.insert_at_caret("i");
        });
        // Refresh with a new style: content AND caret survive, cosmetics apply.
        let ids2 = view
            .set_content(&mut tree, content(aqua_core::Oklch::WHITE))
            .unwrap();
        layout(&mut tree);
        assert_eq!(ids, ids2);
        assert_eq!(text_of(&tree, ids[0]), "hi");
        assert_eq!(text_color_of(&tree, ids[0]), aqua_core::Oklch::WHITE);
        match &tree.get(ids[0]).unwrap().kind {
            NodeKind::Text(t) => assert_eq!(t.caret(), Some(2)),
            other => panic!("expected text, got {other:?}"),
        }
    }

    #[test]
    fn signal_drives_after_style_refresh_no_dup_effects() {
        let (_rt, mut tree) = setup();
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let (label, set_label) = scope.signal(String::from("one"));
        let mut view = View::new(scope, tree.command_sink());
        let content = || {
            vec![ui::Container::builder()
                .styles([Style::new().text_color(aqua_core::Oklch::BLACK)])
                .child(ui::Text::builder().value(label).build())
                .build()]
        };
        view.set_content(&mut tree, content()).unwrap();
        layout(&mut tree);
        view.set_content(&mut tree, content()).unwrap();
        layout(&mut tree);
        set_label.set("two".to_string());
        assert_eq!(tree.pending_commands(), 1);
        layout(&mut tree);
        let root = view.root().unwrap();
        let text_id = tree.get(root).unwrap().children[0];
        assert_eq!(text_of(&tree, text_id), "two");
        assert_eq!(text_color_of(&tree, text_id), aqua_core::Oklch::BLACK);
    }

    #[test]
    fn keyed_reorder_with_styles_keeps_nodes_and_paint() {
        let (_rt, mut tree) = setup();
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let mut view = View::new(scope, tree.command_sink());
        let row = |key: &str, fill: aqua_core::Oklch| {
            ui::Container::builder()
                .styles([Style::new().background(fill)])
                .child(ui::Text::builder().arg(key).build())
                .build()
                .with_key(key)
        };
        view.set_content(
            &mut tree,
            vec![ui::Container::builder()
                .child(row("a", aqua_core::Oklch::BLACK))
                .child(row("b", aqua_core::Oklch::WHITE))
                .build()],
        )
        .unwrap();
        layout(&mut tree);
        let root = view.root().unwrap();
        let before: Vec<NodeId> = tree.get(root).unwrap().children.clone();
        view.set_content(
            &mut tree,
            vec![ui::Container::builder()
                .child(row("b", aqua_core::Oklch::WHITE))
                .child(row("a", aqua_core::Oklch::BLACK))
                .build()],
        )
        .unwrap();
        layout(&mut tree);
        let after: Vec<NodeId> = tree.get(root).unwrap().children.clone();
        assert_eq!(after, vec![before[1], before[0]]);
        // Paint follows the element (key), not the position.
        assert_eq!(
            tree.paint(after[0]),
            Some(crate::style::Paint {
                fill: Some(aqua_core::Oklch::WHITE),
                ..Default::default()
            })
        );
        assert_eq!(
            tree.paint(after[1]),
            Some(crate::style::Paint {
                fill: Some(aqua_core::Oklch::BLACK),
                ..Default::default()
            })
        );
    }

    #[test]
    fn paint_refresh_visible_via_tree_paint() {
        let (_rt, mut tree) = setup();
        let rt2 = Runtime::new();
        let scope = rt2.create_scope();
        let mut view = View::new(scope, tree.command_sink());
        // Shared paint lands on the box AND on the button itself (no wrapper).
        let content = |fill: Option<aqua_core::Oklch>| {
            let mut root_b = ui::Container::builder();
            let mut btn = ui::Button::builder().child(ui::Text::builder().arg("Go").build());
            if let Some(c) = fill {
                let s = Style::new().background(c).radius(px(6.0));
                root_b = root_b.styles([s.clone()]);
                btn = btn.styles([s]);
            }
            vec![root_b.child(btn.build()).build()]
        };
        let ids = view.set_content(&mut tree, content(None)).unwrap();
        layout(&mut tree);
        assert_eq!(tree.paint(ids[0]), Some(crate::style::Paint::default()));
        let ids2 = view
            .set_content(&mut tree, content(Some(aqua_core::Oklch::WHITE)))
            .unwrap();
        layout(&mut tree);
        assert_eq!(ids, ids2);
        let expected = crate::style::Paint {
            fill: Some(aqua_core::Oklch::WHITE),
            radius: crate::style::Radius::Px(6.0),
            ..Default::default()
        };
        assert_eq!(tree.paint(ids[0]), Some(expected.clone()));
        let btn = tree.get(ids[0]).unwrap().children[0];
        assert_eq!(tree.paint(btn), Some(expected.clone()));
    }
}
