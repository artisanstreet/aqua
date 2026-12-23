use aqua_core::NodeId;
use aqua_reactive::Origin;

use super::UiTree;
use crate::incremental::FullLayout;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TreeWork {
    pub elements_built: usize,
    pub elements_unchanged: usize,
    pub specs_changed: usize,
    pub rows_built: usize,
    pub keys_read: usize,
    pub items_compared: usize,
    pub nodes_bound: usize,
    pub semantics_nodes: usize,
    pub observers_run: usize,
    pub full_layout: Option<FullLayout>,
}

impl UiTree {
    #[must_use]
    pub fn work(&self) -> TreeWork {
        self.work.get()
    }

    pub fn take_work(&self) -> TreeWork {
        self.work.take()
    }

    pub(crate) fn count_work(&self, count: impl FnOnce(&mut TreeWork)) {
        let mut work = self.work.get();
        count(&mut work);
        self.work.set(work);
    }

    pub(crate) fn finish_refresh(&mut self, node: NodeId, origin: Origin, content_version: u64) {
        if let Some(record) = self.nodes.get_mut(node.raw()) {
            record.origin = origin;
        }
        let changed = self.dirty.content_version != content_version;
        self.count_work(|work| match changed {
            true => work.specs_changed += 1,
            false => work.elements_unchanged += 1,
        });
    }
}
