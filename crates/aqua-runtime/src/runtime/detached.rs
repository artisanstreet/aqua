use aqua_core::{DisplayItem, NodeId, Rect};
use aqua_ui::overlay::{OverlayId, PopupSurface};

use super::Runtime;

#[derive(Clone, Debug, PartialEq)]
pub struct DetachedPopup {
    pub overlay: OverlayId,
    pub bounds: Rect,
    pub ink: Rect,
    pub items: Vec<(NodeId, DisplayItem)>,
}

impl Runtime {
    pub fn set_popup_surface(&mut self, surface: PopupSurface) -> bool {
        self.host.set_popup_surface(&mut self.tree, surface)
    }

    #[must_use]
    pub fn detached_popups(&self) -> Vec<DetachedPopup> {
        let roots = self.host.detached_popups(&self.tree);
        if roots.is_empty() {
            return Vec::new();
        }
        let mut popups: Vec<_> = roots
            .iter()
            .map(|root| DetachedPopup {
                overlay: root.overlay,
                bounds: root.bounds,
                ink: root.bounds,
                items: Vec::new(),
            })
            .collect();
        let mut previous = None;
        for (key, id) in &self.frame.scene_order {
            let node = key.node();
            let index = match previous {
                Some((seen, index)) if seen == node => index,
                None | Some(_) => self
                    .portal_root(node)
                    .and_then(|portal| roots.iter().position(|root| root.root == portal)),
            };
            previous = Some((node, index));
            if let Some(index) = index {
                let popup = &mut popups[index];
                let item = self
                    .frame
                    .scene
                    .get(*id)
                    .expect("invariant: the current scene order contains live items");
                if node == roots[index].root
                    && let Some(painted) = item.bounds()
                {
                    popup.ink = popup.ink.union(painted);
                }
                popup.items.push((*id, item.clone()));
            }
        }
        for (root, popup) in roots.iter().zip(&mut popups) {
            let still = popup.ink;
            popup.ink = self
                .host
                .popup_travel(root.root)
                .fold(still, |reach, (x, y)| reach.union(still.translate(x, y)));
        }
        popups
    }

    pub fn dismiss_detached_popups(&mut self) -> bool {
        let closed = self.host.dismiss_detached(&mut self.tree);
        self.sync_bound_popups();
        !closed.is_empty()
    }
}
