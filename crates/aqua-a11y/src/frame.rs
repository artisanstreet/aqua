use accesskit::{Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};

use crate::tree::FRAME_NODE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frame {
    Bare,
    Titled,
    Window,
}

impl Frame {
    pub(crate) fn present(
        self,
        title: &str,
        root: NodeId,
        root_node: Option<&Node>,
        mut update: TreeUpdate,
    ) -> TreeUpdate {
        match self {
            Self::Bare => update,
            Self::Titled => {
                for (id, node) in &mut update.nodes {
                    if *id == root {
                        *node = titled(title, node.clone());
                    }
                }
                update
            }
            Self::Window => {
                update
                    .nodes
                    .push((FRAME_NODE, window(title, root, root_node)));
                update.tree = Some(TreeInfo::new(FRAME_NODE));
                update
            }
        }
    }

    pub(crate) fn retitled(
        self,
        title: &str,
        root: NodeId,
        root_node: &Node,
        focus: NodeId,
    ) -> Option<TreeUpdate> {
        let (tree_root, node) = match self {
            Self::Bare => return None,
            Self::Titled => (root, (root, titled(title, root_node.clone()))),
            Self::Window => (
                FRAME_NODE,
                (FRAME_NODE, window(title, root, Some(root_node))),
            ),
        };
        Some(TreeUpdate {
            nodes: vec![node],
            tree: Some(TreeInfo::new(tree_root)),
            tree_id: TreeId::ROOT,
            focus,
        })
    }
}

fn titled(title: &str, mut node: Node) -> Node {
    if node.label().is_none() && !title.is_empty() {
        node.set_label(title);
    }
    node
}

fn window(title: &str, root: NodeId, root_node: Option<&Node>) -> Node {
    let mut node = Node::new(Role::Window);
    node.set_children(vec![root]);
    match (title, root_node.and_then(Node::label)) {
        ("", Some(label)) => node.set_label(label),
        ("", None) => {}
        (title, _) => node.set_label(title),
    }
    node
}
