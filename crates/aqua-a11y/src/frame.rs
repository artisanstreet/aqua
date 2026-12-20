use accesskit::{Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frame {
    Bare,
    Titled,
    Window,
}

impl Frame {
    pub(crate) fn present(self, title: &str, root: NodeId, mut update: TreeUpdate) -> TreeUpdate {
        if self == Self::Bare {
            return update;
        }
        for (id, node) in &mut update.nodes {
            if *id == root {
                *node = self.frame(title, node.clone());
            }
        }
        update
    }

    pub(crate) fn retitled(
        self,
        title: &str,
        root: NodeId,
        root_node: &Node,
        focus: NodeId,
    ) -> Option<TreeUpdate> {
        if self == Self::Bare {
            return None;
        }
        Some(TreeUpdate {
            nodes: vec![(root, self.frame(title, root_node.clone()))],
            tree: Some(TreeInfo::new(root)),
            tree_id: TreeId::ROOT,
            focus,
        })
    }

    fn frame(self, title: &str, mut node: Node) -> Node {
        if self == Self::Window {
            node.set_role(Role::Window);
        }
        if node.label().is_none() && !title.is_empty() {
            node.set_label(title);
        }
        node
    }
}
