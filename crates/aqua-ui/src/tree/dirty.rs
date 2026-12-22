use aqua_core::{NodeId, Oklch};

use super::{NodeKind, UiTree};

impl UiTree {
    /// Content version: bumped by every paint- or layout-affecting mutation.
    /// Hosts skip scene re-emission while this is unchanged.
    #[must_use]
    pub fn content_version(&self) -> u64 {
        self.content_version
    }

    pub fn invalidation_epoch(&self) -> u64 {
        self.content_version
            .wrapping_add(self.semantics_version)
            .wrapping_add(self.sink.invalidation_counter.get())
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
        if self.paint_coverage == crate::incremental::PaintCoverage::Full {
            return;
        }
        self.own_paint_changes.remove(&id);
        self.paint_changes.insert(id);
        if self.paint_changes.len() > 1
            && self.paint_changes.len().saturating_mul(4) >= self.nodes.len()
        {
            self.paint_coverage = crate::incremental::PaintCoverage::Full;
            self.paint_changes.clear();
            self.own_paint_changes.clear();
        }
    }

    pub(crate) fn touch_paint(&mut self, id: NodeId) {
        self.last_hit.take();
        self.note_paint_change(id);
        if self
            .get(id)
            .is_some_and(|record| matches!(record.kind, NodeKind::Text(_)))
        {
            self.text_index.candidates.insert(id);
        }
        self.trace_work(id, crate::program::WorkStage::PaintInvalidated);
        self.content_version += 1;
        self.non_fill_version = self.content_version;
        let rev = self.content_version;
        if let Some(rec) = self.nodes.get_mut(id.raw()) {
            rec.paint_rev = rev;
            rec.dirty_paint = true;
        }
    }

    pub fn descriptor_version(&self) -> u64 {
        self.non_fill_version
    }

    pub(super) fn invalidate_fill_changes(&mut self) {
        self.non_fill_version = self.content_version;
        self.fill_changes.clear();
        self.srgba_changes.clear();
    }

    pub(super) fn touch_fill(&mut self, id: NodeId, fill: Oklch) {
        self.content_version += 1;
        if let Some(record) = self.nodes.get_mut(id.raw()) {
            record.paint_rev = self.content_version;
            record.dirty_paint = true;
        }
        if self.paint_coverage == crate::incremental::PaintCoverage::Sparse
            || self.non_fill_version <= self.fill_base
        {
            self.fill_changes
                .push(aqua_core::FillPatch { node: id, fill });
        }
    }

    pub fn take_pending_fills(&mut self) -> Vec<aqua_core::FillPatch> {
        std::mem::take(&mut self.fill_changes)
    }

    pub fn take_fill_changes(&mut self) -> Option<Vec<aqua_core::FillPatch>> {
        if self.non_fill_version > self.fill_base || !self.srgba_changes.is_empty() {
            return None;
        }
        self.fill_base = self.content_version;
        Some(std::mem::take(&mut self.fill_changes))
    }

    pub fn take_color_changes(
        &mut self,
    ) -> Option<(Vec<aqua_core::FillPatch>, Option<aqua_core::SrgbaFillBatch>)> {
        if self.non_fill_version > self.fill_base {
            return None;
        }
        self.fill_base = self.content_version;
        let srgba = if self.srgba_changes.is_empty() {
            None
        } else {
            let next = self.srgba_changes.sibling();
            Some(std::mem::replace(&mut self.srgba_changes, next))
        };
        Some((std::mem::take(&mut self.fill_changes), srgba))
    }

    pub fn acknowledge_fills(&mut self) {
        self.fill_base = self.content_version;
        self.fill_changes.clear();
        self.srgba_changes.clear();
    }

    pub fn recycle_fill_changes(&mut self, mut changes: Vec<aqua_core::FillPatch>) {
        changes.clear();
        if self.fill_changes.is_empty() && changes.capacity() > self.fill_changes.capacity() {
            self.fill_changes = changes;
        }
    }

    pub(crate) fn invalidate_bindings(&mut self, id: NodeId) {
        if let Some(record) = self.nodes.get_mut(id.raw()) {
            record.plain_bindings = false;
        }
    }

    pub(crate) fn stable_plain_refresh(&self) -> bool {
        self.pending_commands() == 0 && self.portal_roots.is_empty() && self.exiting.is_empty()
    }

    pub(super) fn invalidate_paint(&mut self, id: NodeId, own_only: bool) {
        let local = own_only
            && self.paint_coverage == crate::incremental::PaintCoverage::Sparse
            && (!self.paint_changes.contains(&id) || self.own_paint_changes.contains(&id));
        self.touch_paint(id);
        if local && self.paint_coverage == crate::incremental::PaintCoverage::Sparse {
            self.own_paint_changes.insert(id);
        }
    }

    pub fn trace_work(&self, node: NodeId, stage: crate::program::WorkStage) {
        if !self.update_log.enabled() {
            return;
        }
        let mut sources = Vec::new();
        let mut cursor = Some(node);
        while let Some(id) = cursor {
            for cause in self.update_log.causes(id) {
                if !sources.contains(&cause) {
                    sources.push(cause);
                }
            }
            cursor = self.get(id).and_then(|record| record.parent);
        }
        self.update_log.work(node, stage, sources);
    }

    pub fn finish_update_traces(&self) {
        self.update_log.finish();
    }

    pub fn update_log(&self) -> crate::program::UpdateLog {
        self.update_log.clone()
    }

    pub fn pending_paint_nodes(&self) -> Vec<NodeId> {
        match self.paint_coverage {
            crate::incremental::PaintCoverage::Sparse => {
                self.paint_changes.iter().copied().collect()
            }
            crate::incremental::PaintCoverage::Full => self.traverse(),
        }
    }
}
