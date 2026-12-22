use std::collections::HashMap;

use aqua_text::document::{SelectionDocumentId, SelectionSourceId};
use aqua_ui::collection_runtime::{SelectionBatchOwner, SelectionSourceBatch};

struct CommittedBatch {
    identity: u64,
    revision: u64,
    sources: Vec<SelectionSourceId>,
}

#[derive(Default)]
pub(super) struct CommittedBatches {
    batches: HashMap<(SelectionDocumentId, SelectionBatchOwner), CommittedBatch>,
    owners: HashMap<(SelectionDocumentId, SelectionSourceId), SelectionBatchOwner>,
}

impl CommittedBatches {
    pub(super) fn holds(&self, batch: &SelectionSourceBatch) -> bool {
        self.batches
            .get(&(batch.document(), batch.owner()))
            .is_some_and(|existing| {
                existing.identity == batch.identity() && existing.revision == batch.revision()
            })
    }

    pub(super) fn owner(
        &self,
        document: SelectionDocumentId,
        source: SelectionSourceId,
    ) -> Option<SelectionBatchOwner> {
        self.owners.get(&(document, source)).copied()
    }

    pub(super) fn commit(&mut self, batch: &SelectionSourceBatch) {
        let (document, owner) = (batch.document(), batch.owner());
        self.release(document, owner);
        let sources: Vec<_> = batch.sources().iter().map(|source| source.id).collect();
        self.owners
            .extend(sources.iter().map(|source| ((document, *source), owner)));
        self.batches.insert(
            (document, owner),
            CommittedBatch {
                identity: batch.identity(),
                revision: batch.revision(),
                sources,
            },
        );
    }

    pub(super) fn release(&mut self, document: SelectionDocumentId, owner: SelectionBatchOwner) {
        if let Some(batch) = self.batches.remove(&(document, owner)) {
            for source in batch.sources {
                self.owners.remove(&(document, source));
            }
        }
    }

    pub(super) fn invalidate(
        &mut self,
        document: SelectionDocumentId,
        sources: impl IntoIterator<Item = SelectionSourceId>,
    ) {
        for source in sources {
            if let Some(owner) = self.owner(document, source) {
                self.release(document, owner);
            }
        }
    }

    pub(super) fn clear(&mut self) {
        self.batches.clear();
        self.owners.clear();
    }
}
