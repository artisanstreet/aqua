use aqua_core::{DisplayItem, NodeId};
use aqua_ui::tree::NodeKind;

use super::frame::SceneKey;
use super::Runtime;

#[derive(Clone, Copy)]
struct FillSlot {
    generation: u32,
    cached: u32,
    scene: NodeId,
}

#[derive(Default)]
pub(super) struct FillState {
    slots: Vec<Option<FillSlot>>,
    pub(super) dirty: bool,
}

impl Runtime {
    pub(super) fn rebuild_fill_slots(&mut self) {
        self.fills.slots.clear();
        self.work.scene_entries_touched += self.frame.cached_scene.len();
        for (cached, (key, item)) in self.frame.cached_scene.iter().enumerate() {
            let SceneKey::Tree { node, op: 0 } = *key else {
                continue;
            };
            if !matches!(
                item,
                DisplayItem::Rect { .. } | DisplayItem::Quad { .. } | DisplayItem::SrgbaRect { .. }
            ) {
                continue;
            }
            if !self.tree.get(node).is_some_and(
                |record| matches!(&record.kind, NodeKind::Box(content) if content.plain_paint()),
            ) {
                continue;
            }
            let Some(scene) = self.frame.scene_map.get(key).copied() else {
                continue;
            };
            let Ok(cached) = u32::try_from(cached) else {
                continue;
            };
            let raw = node.raw();
            let index = raw.index as usize;
            if self.fills.slots.len() <= index {
                self.fills.slots.resize(index + 1, None);
            }
            self.fills.slots[index] = Some(FillSlot {
                generation: raw.generation,
                cached,
                scene,
            });
        }
    }

    pub(super) fn patch_fill_changes(&mut self) -> bool {
        let Some((changes, mut srgba)) = self.tree.take_color_changes() else {
            return false;
        };
        let valid = changes.iter().all(|patch| {
            self.fills
                .slots
                .get(patch.node.raw().index as usize)
                .and_then(|slot| *slot)
                .is_some_and(|slot| {
                    slot.generation == patch.node.raw().generation
                        && self.frame.scene.update_fill(slot.scene, patch.fill)
                })
        });
        if !valid {
            self.tree.recycle_fill_changes(changes);
            return false;
        }
        if let Some(mut batch) = srgba.take() {
            let count = batch.len();
            let mapped = batch.iter_mut().all(|patch| {
                self.fills
                    .slots
                    .get(patch.node.raw().index as usize)
                    .and_then(|slot| *slot)
                    .is_some_and(|slot| {
                        if slot.generation != patch.node.raw().generation {
                            return false;
                        }
                        patch.node = slot.scene;
                        true
                    })
            });
            if !mapped || !self.frame.scene.apply_srgba_batch(batch) {
                self.tree.recycle_fill_changes(changes);
                return false;
            }
            self.work.frame.scene_items_reconciled += count;
        }
        self.work.frame.scene_items_reconciled += changes.len();
        self.fills.dirty = true;
        self.tree.recycle_fill_changes(changes);
        true
    }

    pub(super) fn apply_pending_fills(&mut self) -> bool {
        let changes = self.tree.take_pending_fills();
        if changes.is_empty() {
            return true;
        }
        let valid = changes.iter().all(|patch| {
            self.fills
                .slots
                .get(patch.node.raw().index as usize)
                .and_then(|slot| *slot)
                .is_some_and(|slot| {
                    slot.generation == patch.node.raw().generation
                        && self.frame.scene.update_fill(slot.scene, patch.fill)
                })
        });
        let count = changes.len();
        self.tree.recycle_fill_changes(changes);
        if valid {
            self.work.frame.scene_items_reconciled += count;
            self.fills.dirty = true;
            self.tree.acknowledge_fills();
        }
        valid
    }
    pub(super) fn sync_cached_fills(&mut self) {
        if !self.fills.dirty {
            return;
        }
        for slot in self.fills.slots.iter().flatten() {
            self.work.scene_entries_touched += 1;
            if let Some(item) = self.frame.scene.get(slot.scene) {
                self.frame.cached_scene[slot.cached as usize].1 = item.clone();
            }
        }
        self.fills.dirty = false;
    }
}
