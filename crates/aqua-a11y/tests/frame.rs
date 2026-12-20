use std::sync::Arc;

use accesskit::{Node, NodeId as AkNodeId, Role as AkRole, TreeUpdate};
use aqua_a11y::{pack_node_id, A11yBridge, Frame};
use aqua_core::{NodeId, RawId, Role, SemanticNode};
use aqua_protocol::{A11yNode, AccessTreeUpdate};

fn id(index: u32) -> NodeId {
    NodeId::from_raw(RawId {
        index,
        generation: 1,
    })
}

fn node(index: u32, role: Role, label: &str, children: Vec<NodeId>) -> A11yNode {
    let mut semantic = SemanticNode::new(id(index), role);
    semantic.label = label.to_owned();
    A11yNode {
        semantic,
        bounds: None,
        scroll: aqua_core::Point::ZERO,
        children,
        text: None,
    }
}

fn window(root_label: &str) -> AccessTreeUpdate {
    AccessTreeUpdate {
        root: id(0),
        focus: id(1),
        nodes: vec![
            node(0, Role::Group, root_label, vec![id(1)]),
            node(1, Role::Button, "Save", vec![]),
        ],
    }
}

fn published(update: &TreeUpdate, id: AkNodeId) -> &Node {
    &update
        .nodes
        .iter()
        .find(|(published, _)| *published == id)
        .unwrap_or_else(|| panic!("{id:?} is in the update"))
        .1
}

fn connected(frame: Frame) -> Arc<A11yBridge> {
    let bridge = A11yBridge::framed(Arc::new(|| {}), frame);
    bridge.connect();
    bridge
}

#[test]
fn a_titled_root_follows_the_window_title_until_the_app_names_it() {
    let bridge = connected(Frame::Titled);
    let root = pack_node_id(id(0));
    assert!(bridge.retitle("Notes").is_none());
    let full = bridge.snapshot(&window("")).unwrap();
    assert_eq!(published(&full, root).label(), Some("Notes"));

    let retitled = bridge.retitle("Notes (edited)").unwrap();
    assert_eq!(retitled.nodes.len(), 1);
    assert_eq!(published(&retitled, root).label(), Some("Notes (edited)"));
    assert_eq!(retitled.focus, pack_node_id(id(1)));
    assert!(bridge.retitle("Notes (edited)").is_none());

    let named = bridge.snapshot(&window("Inbox")).unwrap();
    assert_eq!(published(&named, root).label(), Some("Inbox"));
    let retitled = bridge.retitle("Mail").unwrap();
    assert_eq!(published(&retitled, root).label(), Some("Inbox"));
}

#[test]
fn a_window_frame_presents_the_app_root_as_the_titled_window() {
    let bridge = connected(Frame::Window);
    let root = pack_node_id(id(0));
    bridge.retitle("Preferences");
    let full = bridge.snapshot(&window("")).unwrap();
    assert_eq!(full.tree.as_ref().map(|tree| tree.root), Some(root));
    assert_eq!(published(&full, root).role(), AkRole::Window);
    assert_eq!(published(&full, root).label(), Some("Preferences"));

    let retitled = bridge.retitle("Preferences (unsaved)").unwrap();
    assert_eq!(retitled.nodes.len(), 1);
    assert_eq!(published(&retitled, root).role(), AkRole::Window);
    assert_eq!(
        published(&retitled, root).label(),
        Some("Preferences (unsaved)")
    );
}

#[test]
fn a_title_set_while_no_client_listens_arrives_with_the_next_full_tree() {
    let bridge = A11yBridge::framed(Arc::new(|| {}), Frame::Window);
    assert!(bridge.retitle("Offline").is_none());
    bridge.connect();
    let full = bridge.snapshot(&window("")).unwrap();
    assert_eq!(
        published(&full, pack_node_id(id(0))).label(),
        Some("Offline")
    );
}

#[test]
fn a_bare_frame_publishes_the_app_tree_as_is() {
    let bridge = connected(Frame::Bare);
    let full = bridge.snapshot(&window("")).unwrap();
    assert_eq!(full.tree.map(|tree| tree.root), Some(pack_node_id(id(0))));
    assert!(full
        .nodes
        .iter()
        .all(|(_, node)| node.role() != AkRole::Window));
    assert!(bridge.retitle("Ignored").is_none());
}
