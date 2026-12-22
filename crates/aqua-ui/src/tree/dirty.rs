use std::collections::HashSet;
use std::rc::Rc;

use aqua_core::hash::FastBuild;
use aqua_core::{FillPatch, NodeId, Oklch, SrgbaFillBatch};

use super::{NodeKind, UiTree};
use crate::incremental::PaintCoverage;
use crate::program::UpdateLog;

pub(crate) struct DirtyState {
    pub(super) content_version: u64,
    pub(super) non_fill_version: u64,
    pub(super) fill_base: u64,
    pub(crate) fill_owner: Rc<()>,
    pub(super) fill_changes: Vec<FillPatch>,
    pub(super) srgba_changes: SrgbaFillBatch,
    pub(super) paint_changes: HashSet<NodeId, FastBuild>,
    pub(super) own_paint_changes: HashSet<NodeId, FastBuild>,
    pub(super) paint_coverage: PaintCoverage,
    pub(super) update_log: UpdateLog,
}

impl Default for DirtyState {
    fn default() -> Self {
        Self {
            content_version: 0,
            non_fill_version: 0,
            fill_base: 0,
            fill_owner: Rc::new(()),
            fill_changes: Vec::new(),
            srgba_changes: SrgbaFillBatch::default(),
            paint_changes: HashSet::default(),
            own_paint_changes: HashSet::default(),
            paint_coverage: PaintCoverage::Sparse,
            update_log: UpdateLog::default(),
        }
    }
}

impl UiTree {
    /// Content version: bumped by every paint- or layout-affecting mutation.
    /// Hosts skip scene re-emission while this is unchanged.
    #[must_use]
    pub fn content_version(&self) -> u64 {
        self.dirty.content_version
    }

    pub fn invalidation_epoch(&self) -> u64 {
        self.dirty
            .content_version
            .wrapping_add(self.semantics.version)
            .wrapping_add(self.commands.sink.invalidation_counter.get())
    }

    /// Nodes whose `paint_rev` is newer than `since` (changed paint, in no
    /// particular order). A linear arena scan — for host invalidation
    /// listing, not per-op hot paths (the render store elides identical
    /// items per node).
    pub fn changed_paint(&self, since: u64) -> Vec<NodeId> {
        self.nodes
            .iter()
            .filter(|(_, r)| r.paint_rev > since)
            .map(|(id, _)| NodeId::from_raw(id))
            .collect()
    }

    pub(super) fn note_paint_change(&mut self, id: NodeId) {
        if self.dirty.paint_coverage == crate::incremental::PaintCoverage::Full {
            return;
        }
        self.dirty.own_paint_changes.remove(&id);
        self.dirty.paint_changes.insert(id);
        if self.dirty.paint_changes.len() > 1
            && self.dirty.paint_changes.len().saturating_mul(4) >= self.nodes.len()
        {
            self.dirty.paint_coverage = crate::incremental::PaintCoverage::Full;
            self.dirty.paint_changes.clear();
            self.dirty.own_paint_changes.clear();
        }
    }

    pub(crate) fn touch_paint(&mut self, id: NodeId) {
        self.scene.last_hit.take();
        self.note_paint_change(id);
        if self
            .get(id)
            .is_some_and(|record| matches!(record.kind, NodeKind::Text(_)))
        {
            self.text.index.candidates.insert(id);
        }
        self.trace_work(id, crate::program::WorkStage::PaintInvalidated);
        self.dirty.content_version += 1;
        self.dirty.non_fill_version = self.dirty.content_version;
        let rev = self.dirty.content_version;
        if let Some(rec) = self.nodes.get_mut(id.raw()) {
            rec.paint_rev = rev;
            rec.dirty_paint = true;
        }
    }

    pub fn descriptor_version(&self) -> u64 {
        self.dirty.non_fill_version
    }

    pub(super) fn invalidate_fill_changes(&mut self) {
        self.dirty.non_fill_version = self.dirty.content_version;
        self.dirty.fill_changes.clear();
        self.dirty.srgba_changes.clear();
    }

    pub(super) fn touch_fill(&mut self, id: NodeId, fill: Oklch) {
        self.dirty.content_version += 1;
        if let Some(record) = self.nodes.get_mut(id.raw()) {
            record.paint_rev = self.dirty.content_version;
            record.dirty_paint = true;
        }
        if self.dirty.paint_coverage == crate::incremental::PaintCoverage::Sparse
            || self.dirty.non_fill_version <= self.dirty.fill_base
        {
            self.dirty
                .fill_changes
                .push(aqua_core::FillPatch { node: id, fill });
        }
    }

    pub fn take_pending_fills(&mut self) -> Vec<aqua_core::FillPatch> {
        std::mem::take(&mut self.dirty.fill_changes)
    }

    pub fn take_fill_changes(&mut self) -> Option<Vec<aqua_core::FillPatch>> {
        if self.dirty.non_fill_version > self.dirty.fill_base
            || !self.dirty.srgba_changes.is_empty()
        {
            return None;
        }
        self.dirty.fill_base = self.dirty.content_version;
        Some(std::mem::take(&mut self.dirty.fill_changes))
    }

    pub fn take_color_changes(
        &mut self,
    ) -> Option<(Vec<aqua_core::FillPatch>, Option<aqua_core::SrgbaFillBatch>)> {
        if self.dirty.non_fill_version > self.dirty.fill_base {
            return None;
        }
        self.dirty.fill_base = self.dirty.content_version;
        let srgba = if self.dirty.srgba_changes.is_empty() {
            None
        } else {
            let next = self.dirty.srgba_changes.sibling();
            Some(std::mem::replace(&mut self.dirty.srgba_changes, next))
        };
        Some((std::mem::take(&mut self.dirty.fill_changes), srgba))
    }

    pub fn acknowledge_fills(&mut self) {
        self.dirty.fill_base = self.dirty.content_version;
        self.dirty.fill_changes.clear();
        self.dirty.srgba_changes.clear();
    }

    pub fn recycle_fill_changes(&mut self, mut changes: Vec<aqua_core::FillPatch>) {
        changes.clear();
        if self.dirty.fill_changes.is_empty()
            && changes.capacity() > self.dirty.fill_changes.capacity()
        {
            self.dirty.fill_changes = changes;
        }
    }

    pub(crate) fn invalidate_bindings(&mut self, id: NodeId) {
        if let Some(record) = self.nodes.get_mut(id.raw()) {
            record.plain_bindings = false;
        }
    }

    pub(crate) fn stable_plain_refresh(&self) -> bool {
        self.pending_commands() == 0
            && self.topology.portal_roots.is_empty()
            && self.topology.exiting.is_empty()
    }

    pub(super) fn invalidate_paint(&mut self, id: NodeId, own_only: bool) {
        let local = own_only
            && self.dirty.paint_coverage == crate::incremental::PaintCoverage::Sparse
            && (!self.dirty.paint_changes.contains(&id)
                || self.dirty.own_paint_changes.contains(&id));
        self.touch_paint(id);
        if local && self.dirty.paint_coverage == crate::incremental::PaintCoverage::Sparse {
            self.dirty.own_paint_changes.insert(id);
        }
    }

    pub fn trace_work(&self, node: NodeId, stage: crate::program::WorkStage) {
        if !self.dirty.update_log.enabled() {
            return;
        }
        let mut sources = Vec::new();
        let mut cursor = Some(node);
        while let Some(id) = cursor {
            for cause in self.dirty.update_log.causes(id) {
                if !sources.contains(&cause) {
                    sources.push(cause);
                }
            }
            cursor = self.get(id).and_then(|record| record.parent);
        }
        self.dirty.update_log.work(node, stage, sources);
    }

    pub fn finish_update_traces(&self) {
        self.dirty.update_log.finish();
    }

    pub fn update_log(&self) -> crate::program::UpdateLog {
        self.dirty.update_log.clone()
    }

    pub fn pending_paint_nodes(&self) -> Vec<NodeId> {
        match self.dirty.paint_coverage {
            crate::incremental::PaintCoverage::Sparse => {
                self.dirty.paint_changes.iter().copied().collect()
            }
            crate::incremental::PaintCoverage::Full => self.traverse(),
        }
    }
}
