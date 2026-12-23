use std::cell::RefCell;
use std::rc::Rc;

use aqua_core::{NodeId, Point};
use aqua_reactive::{DepTuple, Origin, Scope};
use aqua_ui::{binding::View, element::Element};

use super::{Runtime, RuntimeError};

#[derive(Default)]
pub(super) struct ContentState {
    pub(super) view: Option<View>,
    structural: Rc<RefCell<Option<Element>>>,
}

impl Runtime {
    pub fn scroll_collection_to(
        &mut self,
        key: impl Into<aqua_ui::element::Key>,
        offset: Point,
    ) -> bool {
        let Some((owner, node)) = self.unique_collection_for_key(&key.into()) else {
            return false;
        };
        match owner {
            None => self
                .content
                .view
                .as_mut()
                .is_some_and(|view| view.scroll_collection_to(&mut self.tree, node, offset)),
            Some(overlay) => self
                .overlays
                .bound_popups
                .get_mut(&overlay)
                .is_some_and(|popup| {
                    popup
                        .view
                        .scroll_collection_to(&mut self.tree, node, offset)
                }),
        }
    }

    pub fn collection_follow_state(
        &self,
        key: impl Into<aqua_ui::element::Key>,
    ) -> Option<aqua_ui::collection::FollowState> {
        let (owner, node) = self.unique_collection_for_key(&key.into())?;
        match owner {
            None => self.content.view.as_ref()?.collection_follow_state(node),
            Some(overlay) => self
                .overlays
                .bound_popups
                .get(&overlay)?
                .view
                .collection_follow_state(node),
        }
    }

    pub fn is_collection_following_tail(
        &self,
        key: impl Into<aqua_ui::element::Key>,
    ) -> Option<bool> {
        self.collection_follow_state(key).map(|state| {
            matches!(
                state,
                aqua_ui::collection::FollowState::Tail { is_following: true }
            )
        })
    }

    pub fn set_collection_follow_mode(
        &mut self,
        key: impl Into<aqua_ui::element::Key>,
        mode: aqua_ui::collection::FollowMode,
    ) -> bool {
        let Some((owner, node)) = self.unique_collection_for_key(&key.into()) else {
            return false;
        };
        match owner {
            None => self
                .content
                .view
                .as_mut()
                .is_some_and(|view| view.set_collection_follow_mode(&mut self.tree, node, mode)),
            Some(overlay) => self
                .overlays
                .bound_popups
                .get_mut(&overlay)
                .is_some_and(|popup| {
                    popup
                        .view
                        .set_collection_follow_mode(&mut self.tree, node, mode)
                }),
        }
    }

    pub fn pause_collection_following_tail(
        &mut self,
        key: impl Into<aqua_ui::element::Key>,
    ) -> bool {
        let Some((owner, node)) = self.unique_collection_for_key(&key.into()) else {
            return false;
        };
        match owner {
            None => self
                .content
                .view
                .as_mut()
                .is_some_and(|view| view.pause_collection_following_tail(&mut self.tree, node)),
            Some(overlay) => self
                .overlays
                .bound_popups
                .get_mut(&overlay)
                .is_some_and(|popup| {
                    popup
                        .view
                        .pause_collection_following_tail(&mut self.tree, node)
                }),
        }
    }

    #[must_use]
    pub fn collection_anchor(
        &self,
        key: impl Into<aqua_ui::element::Key>,
    ) -> Option<aqua_ui::collection::CollectionAnchor> {
        let (owner, node) = self.unique_collection_for_key(&key.into())?;
        match owner {
            None => self.content.view.as_ref()?.collection_anchor(node),
            Some(overlay) => self
                .overlays
                .bound_popups
                .get(&overlay)?
                .view
                .collection_anchor(node),
        }
    }

    pub fn set_collection_anchor(
        &mut self,
        key: impl Into<aqua_ui::element::Key>,
        anchor: aqua_ui::collection::CollectionAnchor,
    ) -> bool {
        let Some((owner, node)) = self.unique_collection_for_key(&key.into()) else {
            return false;
        };
        match owner {
            None => self
                .content
                .view
                .as_mut()
                .is_some_and(|view| view.set_collection_anchor(&mut self.tree, node, anchor)),
            Some(overlay) => self
                .overlays
                .bound_popups
                .get_mut(&overlay)
                .is_some_and(|popup| {
                    popup
                        .view
                        .set_collection_anchor(&mut self.tree, node, anchor)
                }),
        }
    }

    pub fn set_collection_row_height(
        &mut self,
        key: impl Into<aqua_ui::element::Key>,
        row: u64,
        intent: aqua_ui::collection::HeightIntent,
    ) -> bool {
        let Some((owner, node)) = self.unique_collection_for_key(&key.into()) else {
            return false;
        };
        match owner {
            None => self.content.view.as_mut().is_some_and(|view| {
                view.set_collection_row_height(&mut self.tree, node, row, intent)
            }),
            Some(overlay) => self
                .overlays
                .bound_popups
                .get_mut(&overlay)
                .is_some_and(|popup| {
                    popup
                        .view
                        .set_collection_row_height(&mut self.tree, node, row, intent)
                }),
        }
    }

    #[must_use]
    pub fn collection_work(
        &self,
        key: impl Into<aqua_ui::element::Key>,
    ) -> Option<aqua_ui::collection::CollectionWork> {
        let (owner, node) = self.unique_collection_for_key(&key.into())?;
        match owner {
            None => self.content.view.as_ref()?.collection_work(node),
            Some(overlay) => self
                .overlays
                .bound_popups
                .get(&overlay)?
                .view
                .collection_work(node),
        }
    }

    pub fn update_collection_item_height(
        &mut self,
        collection_key: impl Into<aqua_ui::element::Key>,
        index: usize,
        height: f32,
    ) -> bool {
        self.content.view.as_mut().is_some_and(|view| {
            view.update_collection_item_height(&mut self.tree, collection_key, index, height)
        })
    }

    pub fn reveal_collection_item(
        &mut self,
        collection_key: impl Into<aqua_ui::element::Key>,
        index: usize,
    ) -> bool {
        self.reveal_collection_item_aligned(
            collection_key,
            index,
            aqua_ui::collection::CollectionRevealAlignment::Nearest,
        )
    }

    pub fn reveal_collection_item_aligned(
        &mut self,
        collection_key: impl Into<aqua_ui::element::Key>,
        index: usize,
        alignment: aqua_ui::collection::CollectionRevealAlignment,
    ) -> bool {
        let Some((owner, node)) = self.unique_collection_for_key(&collection_key.into()) else {
            return false;
        };
        match owner {
            None => self.content.view.as_mut().is_some_and(|view| {
                view.reveal_collection_index_aligned(&mut self.tree, node, index, alignment)
            }),
            Some(overlay) => self
                .overlays
                .bound_popups
                .get_mut(&overlay)
                .is_some_and(|popup| {
                    popup.view.reveal_collection_index_aligned(
                        &mut self.tree,
                        node,
                        index,
                        alignment,
                    )
                }),
        }
    }

    fn unique_collection_for_key(
        &self,
        key: &aqua_ui::element::Key,
    ) -> Option<(Option<aqua_ui::overlay::OverlayId>, NodeId)> {
        let mut matches = Vec::new();
        if let Some(view) = &self.content.view {
            matches.extend(
                view.collection_nodes_for_key(&self.tree, key)
                    .into_iter()
                    .map(|node| (None, node)),
            );
        }
        for (overlay, popup) in &self.overlays.bound_popups {
            matches.extend(
                popup
                    .view
                    .collection_nodes_for_key(&self.tree, key)
                    .into_iter()
                    .map(|node| (Some(*overlay), node)),
            );
        }
        let [(owner, node)] = matches.as_slice() else {
            return None;
        };
        Some((*owner, *node))
    }

    pub fn collection_item_target_aligned(
        &self,
        collection_key: impl Into<aqua_ui::element::Key>,
        index: usize,
        alignment: aqua_ui::collection::CollectionRevealAlignment,
    ) -> Option<Point> {
        let (owner, node) = self.unique_collection_for_key(&collection_key.into())?;
        match owner {
            None => self
                .content
                .view
                .as_ref()?
                .collection_index_target_aligned(&self.tree, node, index, alignment),
            Some(overlay) => self
                .overlays
                .bound_popups
                .get(&overlay)?
                .view
                .collection_index_target_aligned(&self.tree, node, index, alignment),
        }
    }

    pub fn reveal_collection_index(&mut self, container: NodeId, index: usize) -> bool {
        self.content
            .view
            .as_mut()
            .is_some_and(|view| view.reveal_collection_index(&mut self.tree, container, index))
    }

    pub fn reveal_collection_index_aligned(
        &mut self,
        container: NodeId,
        index: usize,
        alignment: aqua_ui::collection::CollectionRevealAlignment,
    ) -> bool {
        self.content.view.as_mut().is_some_and(|view| {
            view.reveal_collection_index_aligned(&mut self.tree, container, index, alignment)
        })
    }

    pub fn mount(&mut self, factory: impl FnOnce(&Scope) -> Element) -> Result<(), RuntimeError> {
        if self.disposed {
            return Err(RuntimeError::Disposed);
        }
        if self.content.view.is_some() {
            return Err(RuntimeError::AlreadyMounted);
        }
        let element = factory(&self.scope);
        let sink = self.tree.command_sink();
        let mut view = View::new(self.runtime.create_scope(), sink);
        view.set_content(&mut self.tree, vec![element])
            .map_err(RuntimeError::Mount)?;
        self.content.view = Some(view);
        self.tree.drain_commands();
        Ok(())
    }

    pub fn mount_reactive<D, F>(&mut self, deps: D, mut render: F) -> Result<(), RuntimeError>
    where
        D: DepTuple,
        F: FnMut(D::Values) -> Element + 'static,
    {
        if self.disposed {
            return Err(RuntimeError::Disposed);
        }
        if self.content.view.is_some() {
            return Err(RuntimeError::AlreadyMounted);
        }
        let sink = self.tree.command_sink();
        let view_scope = self.runtime.create_scope();
        self.content.view = Some(View::new(view_scope.clone(), sink));
        let pending = Rc::clone(&self.content.structural);
        let declared = deps.clone();
        view_scope.effect_tuple(deps, move |values| {
            *pending.borrow_mut() =
                Some(aqua_reactive::read_check::render_scope(&declared, || {
                    render(values)
                }));
        });
        self.runtime.flush();
        self.drain_structural()
    }

    pub(super) fn drain_structural(&mut self) -> Result<(), RuntimeError> {
        let Some(element) = self.content.structural.borrow_mut().take() else {
            return Ok(());
        };
        self.refresh(vec![element])
    }

    #[track_caller]
    pub fn refresh(&mut self, elements: Vec<Element>) -> Result<(), RuntimeError> {
        if self.disposed {
            return Err(RuntimeError::Disposed);
        }
        let Some(view) = self.content.view.as_mut() else {
            return Err(RuntimeError::NoViewMounted);
        };
        let origin = Origin::here();
        let before = self.work.paint_rebuilds.before(&self.tree);
        view.set_content(&mut self.tree, elements)
            .map_err(RuntimeError::Mount)?;
        self.tree.drain_commands();
        let root = view.root().expect("invariant: a refreshed view has a root");
        self.work
            .paint_rebuilds
            .after(&self.tree, before, root, origin);
        Ok(())
    }

    #[track_caller]
    pub fn refresh_subtree(
        &mut self,
        key: impl Into<aqua_ui::element::Key>,
        element: Element,
    ) -> Result<bool, RuntimeError> {
        if self.disposed {
            return Err(RuntimeError::Disposed);
        }
        let Some(view) = self.content.view.as_mut() else {
            return Err(RuntimeError::NoViewMounted);
        };
        let key = key.into();
        let hash = aqua_ui::tree::hash_key(key);
        let Some(node) = self.tree.sole_node_with_key(hash) else {
            return Ok(false);
        };
        let origin = Origin::here();
        let before = self.work.paint_rebuilds.before(&self.tree);
        let refreshed = view
            .refresh_subtree(&mut self.tree, node, element)
            .map_err(RuntimeError::Mount)?;
        self.tree.drain_commands();
        self.work
            .paint_rebuilds
            .after(&self.tree, before, node, origin);
        Ok(refreshed)
    }

    pub fn sync(&mut self) -> Result<(), RuntimeError> {
        if self.disposed {
            return Err(RuntimeError::Disposed);
        }
        self.runtime.flush();
        self.drain_structural()?;
        self.tree.drain_commands();
        Ok(())
    }
}
