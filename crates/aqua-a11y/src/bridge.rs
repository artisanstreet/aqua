use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use accesskit::{NodeId as AkNodeId, TreeId, TreeInfo, TreeUpdate};
use aqua_core::{NodeId, Point};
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

struct Shared {
    frame: Frame,
    title: String,
    focus: Option<AkNodeId>,
    connection: Connection,
    epoch: u64,
    actions: VecDeque<A11yActionRequest>,
    tree: A11yTree,
    cached_root: Option<NodeId>,
    cached_focus: Option<NodeId>,
    cached_nodes: HashMap<NodeId, A11yNode>,
    parent_origins: HashMap<NodeId, Point>,
    published: HashMap<AkNodeId, accesskit::Node>,
}

impl Shared {
    fn present(&mut self, root: NodeId, snapshot: TreeUpdate) -> TreeUpdate {
        self.focus = Some(snapshot.focus);
        let root = pack_node_id(root);
        self.frame
            .present(&self.title, root, self.published.get(&root), snapshot)
    }

    fn clear_cache(&mut self) {
        self.focus = None;
        self.cached_root = None;
        self.cached_focus = None;
        self.cached_nodes.clear();
        self.parent_origins.clear();
        self.published.clear();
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
                focus: None,
                connection: Connection::default(),
                epoch: 0,
                actions: VecDeque::new(),
                tree: A11yTree::default(),
                cached_root: None,
                cached_focus: None,
                cached_nodes: HashMap::new(),
                parent_origins: HashMap::new(),
                published: HashMap::new(),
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
        let (Connection::Connected, Some(root), Some(focus)) =
            (shared.connection, shared.cached_root, shared.focus)
        else {
            return None;
        };
        let root = pack_node_id(root);
        let root_node = shared
            .published
            .get(&root)
            .unwrap_or_else(|| panic!("invariant: the published tree holds its root {root:?}"));
        shared.frame.retitled(&shared.title, root, root_node, focus)
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn connection(&self) -> Connection {
        self.shared().connection
    }

    pub fn epoch(&self) -> u64 {
        self.shared().epoch
    }

    pub fn connect(&self) {
        {
            let mut shared = self.shared();
            shared.connection = Connection::Connected;
            shared.epoch += 1;
            shared.clear_cache();
        }
        (self.waker)();
    }

    pub fn deactivate(&self) {
        {
            let mut shared = self.shared();
            shared.connection = Connection::Dormant;
            shared.clear_cache();
        }
        (self.waker)();
    }

    pub fn snapshot(&self, update: &AccessTreeUpdate) -> Option<TreeUpdate> {
        let mut shared = self.shared();
        match shared.connection {
            Connection::Dormant => None,
            Connection::Connected => {
                if shared.cached_root.is_none() {
                    let snapshot = shared.tree.build(update.root, update.focus, &update.nodes);
                    shared.published.reserve(snapshot.nodes.len());
                    for (id, node) in &snapshot.nodes {
                        shared.published.insert(*id, node.clone());
                    }
                    shared.cached_nodes.reserve(update.nodes.len());
                    for item in &update.nodes {
                        shared.cached_nodes.insert(item.semantic.node, item.clone());
                    }
                    shared.parent_origins = compute_parent_origins(&update.nodes);
                    shared.cached_root = Some(update.root);
                    shared.cached_focus = Some(update.focus);
                    return Some(shared.present(update.root, snapshot));
                }

                let root_changed = shared.cached_root != Some(update.root);
                let focus_changed = shared.cached_focus != Some(update.focus);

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
                    match shared.cached_nodes.get(&id) {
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

                let has_possible_removals =
                    any_added || update.nodes.len() != shared.cached_nodes.len();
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
                    let removed: Vec<NodeId> = shared
                        .cached_nodes
                        .keys()
                        .copied()
                        .filter(|id| !live_ids.contains(id))
                        .collect();
                    if !removed.is_empty() {
                        for &id in &removed {
                            shared.cached_nodes.remove(&id);
                        }
                        shared.tree.remove_owners(&removed, &mut removed_ak_ids);
                    }
                }

                if topology_or_origins_changed {
                    let new_parent_origins = compute_parent_origins(&update.nodes);
                    for (idx, item) in update.nodes.iter().enumerate() {
                        if !is_dirty[idx] {
                            let id = item.semantic.node;
                            let old_origin =
                                shared.parent_origins.get(&id).copied().unwrap_or_default();
                            let new_origin =
                                new_parent_origins.get(&id).copied().unwrap_or_default();
                            if old_origin != new_origin {
                                is_dirty[idx] = true;
                            }
                        }
                    }
                    shared.parent_origins = new_parent_origins;
                }

                let dirty_items: Vec<(usize, bool)> = is_dirty
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, &dirty)| dirty.then_some((idx, input_dirty[idx])))
                    .collect();

                let mut nodes = if dirty_items.is_empty() {
                    Vec::new()
                } else {
                    let Shared {
                        tree,
                        parent_origins,
                        ..
                    } = &mut *shared;
                    tree.update_dirty(
                        &update.nodes,
                        &dirty_items,
                        parent_origins,
                        &mut removed_ak_ids,
                    )
                };

                for ak_id in removed_ak_ids {
                    shared.published.remove(&ak_id);
                }

                nodes.retain(|(id, node)| shared.published.get(id) != Some(node));
                for (id, node) in &nodes {
                    shared.published.insert(*id, node.clone());
                }

                for &(idx, is_input_dirty) in &dirty_items {
                    if is_input_dirty {
                        let item = &update.nodes[idx];
                        shared.cached_nodes.insert(item.semantic.node, item.clone());
                    }
                }

                let focus =
                    shared
                        .tree
                        .resolve_focus(update.root, &update.nodes, focus_owner, root_idx);
                shared.cached_root = Some(update.root);
                shared.cached_focus = Some(update.focus);

                let snapshot = TreeUpdate {
                    nodes,
                    tree: Some(TreeInfo::new(pack_node_id(update.root))),
                    tree_id: TreeId::ROOT,
                    focus,
                };
                Some(shared.present(update.root, snapshot))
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
        self.bridge.connect();
        None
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
