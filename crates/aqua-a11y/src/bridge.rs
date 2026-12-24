use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use accesskit::{NodeId as AkNodeId, TreeId, TreeInfo, TreeUpdate};
use aqua_core::{NodeId, Point, Role};
use aqua_protocol::{A11yActionRequest, A11yNode, AccessTreeUpdate};

use crate::frame::Frame;
use crate::tree::{compute_parent_origins, pack_node_id, space_origin, A11yTree};

pub type WakeFn = Arc<dyn Fn() + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Connection {
    #[default]
    Dormant,
    Connected,
}

struct Seen {
    root: NodeId,
    focus: NodeId,
    nodes: Vec<A11yNode>,
}

struct Mirror {
    root: NodeId,
    focus: NodeId,
    resolved_focus: AkNodeId,
    nodes: HashMap<NodeId, A11yNode>,
    parent_origins: HashMap<NodeId, Point>,
    published: HashMap<AkNodeId, accesskit::Node>,
}

enum Link {
    Dormant(Option<Seen>),
    Awaiting,
    Mirroring(Mirror),
}

impl Link {
    fn connection(&self) -> Connection {
        match self {
            Self::Dormant(_) => Connection::Dormant,
            Self::Awaiting | Self::Mirroring(_) => Connection::Connected,
        }
    }

    fn retire(&mut self) -> Option<Seen> {
        match std::mem::replace(self, Self::Awaiting) {
            Self::Dormant(seen) => seen,
            Self::Awaiting => None,
            Self::Mirroring(mirror) => Some(mirror.retire()),
        }
    }
}

struct Shared {
    frame: Frame,
    title: String,
    link: Link,
    epoch: u64,
    actions: VecDeque<A11yActionRequest>,
    tree: A11yTree,
}

impl Shared {
    fn present(&self, snapshot: TreeUpdate) -> TreeUpdate {
        let Link::Mirroring(mirror) = &self.link else {
            unreachable!("invariant: only a mirrored tree is presented to a client");
        };
        let root = pack_node_id(mirror.root);
        self.frame
            .present(&self.title, root, mirror.published.get(&root), snapshot)
    }

    fn seed(&mut self, root: NodeId, focus: NodeId, items: &[A11yNode]) -> TreeUpdate {
        let snapshot = self.tree.build(root, focus, items);
        self.link = Link::Mirroring(Mirror {
            root,
            focus,
            resolved_focus: snapshot.focus,
            nodes: items
                .iter()
                .map(|item| (item.semantic.node, item.clone()))
                .collect(),
            parent_origins: compute_parent_origins(items),
            published: snapshot.nodes.iter().cloned().collect(),
        });
        self.present(snapshot)
    }
}

pub struct A11yBridge {
    shared: Mutex<Shared>,
    waker: WakeFn,
}

impl A11yBridge {
    pub fn new(waker: WakeFn) -> Arc<Self> {
        Self::framed(waker, Frame::Bare)
    }

    pub fn framed(waker: WakeFn, frame: Frame) -> Arc<Self> {
        Arc::new(Self {
            shared: Mutex::new(Shared {
                frame,
                title: String::new(),
                link: Link::Dormant(None),
                epoch: 0,
                actions: VecDeque::new(),
                tree: A11yTree::default(),
            }),
            waker,
        })
    }

    pub fn retitle(&self, title: &str) -> Option<TreeUpdate> {
        let mut shared = self.shared();
        if shared.title == title {
            return None;
        }
        shared.title = title.to_owned();
        let Link::Mirroring(mirror) = &shared.link else {
            return None;
        };
        let root = pack_node_id(mirror.root);
        let root_node = mirror
            .published
            .get(&root)
            .unwrap_or_else(|| panic!("invariant: the published tree holds its root {root:?}"));
        shared
            .frame
            .retitled(&shared.title, root, root_node, mirror.resolved_focus)
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn connection(&self) -> Connection {
        self.shared().link.connection()
    }

    pub fn editing_focus(&self) -> Option<AkNodeId> {
        let shared = self.shared();
        let Link::Mirroring(mirror) = &shared.link else {
            return None;
        };
        let focused = mirror.nodes.get(&mirror.focus)?;
        matches!(
            focused.semantic.role,
            Role::TextField | Role::TextArea | Role::PasswordField
        )
        .then(|| pack_node_id(mirror.focus))
    }

    pub fn focus_in_modal(&self) -> bool {
        match &self.shared().link {
            Link::Mirroring(mirror) => mirror.focus_in_modal(),
            Link::Dormant(_) | Link::Awaiting => false,
        }
    }

    pub fn epoch(&self) -> u64 {
        self.shared().epoch
    }

    pub fn connect(&self) {
        {
            let mut shared = self.shared();
            shared.link = Link::Awaiting;
            shared.epoch += 1;
        }
        (self.waker)();
    }

    pub fn activate(&self) -> Option<TreeUpdate> {
        let initial = {
            let mut shared = self.shared();
            shared.epoch += 1;
            shared
                .link
                .retire()
                .map(|seen| shared.seed(seen.root, seen.focus, &seen.nodes))
        };
        (self.waker)();
        initial
    }

    pub fn missed_change(&self) {
        if let Link::Dormant(seen) = &mut self.shared().link {
            *seen = None;
        }
    }

    pub fn deactivate(&self) {
        {
            let mut shared = self.shared();
            let seen = shared.link.retire();
            shared.link = Link::Dormant(seen);
        }
        (self.waker)();
    }

    pub fn snapshot(&self, update: &AccessTreeUpdate) -> Option<TreeUpdate> {
        let mut shared = self.shared();
        let Shared { link, tree, .. } = &mut *shared;
        match link {
            Link::Dormant(seen) => {
                *seen = Some(Seen {
                    root: update.root,
                    focus: update.focus,
                    nodes: update.nodes.clone(),
                });
                None
            }
            Link::Awaiting => Some(shared.seed(update.root, update.focus, &update.nodes)),
            Link::Mirroring(mirror) => {
                let snapshot = mirror.advance(tree, update)?;
                Some(shared.present(snapshot))
            }
        }
    }

    pub fn native_action(&self, request: &accesskit::ActionRequest) {
        let translated = self.shared().tree.translate(request);
        if let Some(translated) = translated {
            self.push_action(translated);
        }
    }

    pub fn push_action(&self, request: A11yActionRequest) {
        self.shared().actions.push_back(request);
        (self.waker)();
    }

    pub fn drain_actions(&self) -> Vec<A11yActionRequest> {
        self.shared().actions.drain(..).collect()
    }
}

impl Mirror {
    fn focus_in_modal(&self) -> bool {
        let Some(modal) = self.nodes.values().find(|node| node.semantic.modal) else {
            return false;
        };
        let mut pending = vec![modal.semantic.node];
        while let Some(id) = pending.pop() {
            if id == self.focus {
                return true;
            }
            pending.extend(
                self.nodes
                    .get(&id)
                    .into_iter()
                    .flat_map(|node| node.children.iter().copied()),
            );
        }
        false
    }

    fn retire(self) -> Seen {
        Seen {
            root: self.root,
            focus: self.focus,
            nodes: self.nodes.into_values().collect(),
        }
    }

    fn advance(&mut self, tree: &mut A11yTree, update: &AccessTreeUpdate) -> Option<TreeUpdate> {
        let root_changed = self.root != update.root;
        let focus_changed = self.focus != update.focus;

        let mut is_dirty = vec![false; update.nodes.len()];
        let mut input_dirty = vec![false; update.nodes.len()];
        let mut any_input_dirty = false;
        let mut any_added = false;
        let mut topology_or_origins_changed = false;
        let mut focus_owner: Option<usize> = None;
        let mut root_idx: Option<usize> = None;

        for (idx, item) in update.nodes.iter().enumerate() {
            let id = item.semantic.node;
            if id == update.root {
                root_idx = Some(idx);
            }
            if item.semantic.focused || id == update.focus {
                focus_owner = Some(idx);
            }
            match self.nodes.get(&id) {
                Some(cached) if cached == item => {}
                Some(cached) => {
                    is_dirty[idx] = true;
                    input_dirty[idx] = true;
                    any_input_dirty = true;
                    if space_origin(cached) != space_origin(item)
                        || cached.children != item.children
                    {
                        topology_or_origins_changed = true;
                    }
                }
                None => {
                    is_dirty[idx] = true;
                    input_dirty[idx] = true;
                    any_input_dirty = true;
                    any_added = true;
                    topology_or_origins_changed = true;
                }
            }
        }

        let has_possible_removals = any_added || update.nodes.len() != self.nodes.len();
        if has_possible_removals {
            topology_or_origins_changed = true;
        }

        if !any_input_dirty && !has_possible_removals && !root_changed && !focus_changed {
            return None;
        }

        let mut removed_ak_ids = Vec::new();
        if has_possible_removals {
            let live_ids: HashSet<NodeId> =
                update.nodes.iter().map(|item| item.semantic.node).collect();
            let removed: Vec<NodeId> = self
                .nodes
                .keys()
                .copied()
                .filter(|id| !live_ids.contains(id))
                .collect();
            if !removed.is_empty() {
                for &id in &removed {
                    self.nodes.remove(&id);
                }
                tree.remove_owners(&removed, &mut removed_ak_ids);
            }
        }

        if topology_or_origins_changed {
            let new_parent_origins = compute_parent_origins(&update.nodes);
            for (idx, item) in update.nodes.iter().enumerate() {
                if !is_dirty[idx] {
                    let id = item.semantic.node;
                    let old_origin = self.parent_origins.get(&id).copied().unwrap_or_default();
                    let new_origin = new_parent_origins.get(&id).copied().unwrap_or_default();
                    if old_origin != new_origin {
                        is_dirty[idx] = true;
                    }
                }
            }
            self.parent_origins = new_parent_origins;
        }

        let dirty_items: Vec<(usize, bool)> = is_dirty
            .iter()
            .enumerate()
            .filter_map(|(idx, &dirty)| dirty.then_some((idx, input_dirty[idx])))
            .collect();

        let mut nodes = if dirty_items.is_empty() {
            Vec::new()
        } else {
            tree.update_dirty(
                &update.nodes,
                &dirty_items,
                &self.parent_origins,
                &mut removed_ak_ids,
            )
        };

        for ak_id in removed_ak_ids {
            self.published.remove(&ak_id);
        }

        nodes.retain(|(id, node)| self.published.get(id) != Some(node));
        for (id, node) in &nodes {
            self.published.insert(*id, node.clone());
        }

        for &(idx, is_input_dirty) in &dirty_items {
            if is_input_dirty {
                let item = &update.nodes[idx];
                self.nodes.insert(item.semantic.node, item.clone());
            }
        }

        let focus = tree.resolve_focus(update.root, &update.nodes, focus_owner, root_idx);
        self.root = update.root;
        self.focus = update.focus;
        self.resolved_focus = focus;

        Some(TreeUpdate {
            nodes,
            tree: Some(TreeInfo::new(pack_node_id(update.root))),
            tree_id: TreeId::ROOT,
            focus,
        })
    }
}

pub struct BridgeActivationHandler {
    bridge: Arc<A11yBridge>,
}

impl BridgeActivationHandler {
    pub fn new(bridge: Arc<A11yBridge>) -> Self {
        Self { bridge }
    }
}

impl accesskit::ActivationHandler for BridgeActivationHandler {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.bridge.activate()
    }
}

pub struct BridgeDeactivationHandler {
    bridge: Arc<A11yBridge>,
}

impl BridgeDeactivationHandler {
    pub fn new(bridge: Arc<A11yBridge>) -> Self {
        Self { bridge }
    }
}

impl accesskit::DeactivationHandler for BridgeDeactivationHandler {
    fn deactivate_accessibility(&mut self) {
        self.bridge.deactivate();
    }
}

pub struct BridgeActionHandler {
    bridge: Arc<A11yBridge>,
}

impl BridgeActionHandler {
    pub fn new(bridge: Arc<A11yBridge>) -> Self {
        Self { bridge }
    }
}

impl accesskit::ActionHandler for BridgeActionHandler {
    fn do_action(&mut self, request: accesskit::ActionRequest) {
        self.bridge.native_action(&request);
    }
}
