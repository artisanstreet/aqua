use std::collections::{HashMap, HashSet};

use aqua_core::{DisplayItem, NodeId};
use aqua_ui::incremental::FullEmission;
use aqua_ui::tree::NodeKind;

use super::Runtime;

#[derive(Default)]
pub(super) struct FragmentState {
    pub(super) slots: HashMap<NodeId, Vec<usize>>,
    spans: HashMap<NodeId, std::ops::Range<usize>>,
}

impl Runtime {
    pub(super) fn index_fragments(&mut self) {
        self.fragments.slots.clear();
        self.fragments.spans.clear();
        self.work.scene_entries_touched += self.frame.cached_scene.len();
        for (index, (key, _)) in self.frame.cached_scene.iter().enumerate() {
            self.fragments
                .slots
                .entry(key.node())
                .or_default()
                .push(index);
        }
        for (node, slots) in &self.fragments.slots {
            let start = *slots.first().unwrap();
            let end = *slots.last().unwrap() + 1;
            let leaf = self
                .tree
                .get(*node)
                .is_some_and(|record| record.children.is_empty());
            let closed = matches!(
                self.frame.cached_scene[end - 1].1,
                DisplayItem::PopOpacity
                    | DisplayItem::PopTransform
                    | DisplayItem::PopClip
                    | DisplayItem::PopContentBlur
            );
            if leaf || closed {
                self.fragments.spans.insert(*node, start..end);
            }
        }
    }

    pub(super) fn patch_dirty_scene(
        &mut self,
        version: (u64, u32, u32, u32, u64),
    ) -> Result<(), FullEmission> {
        let previous = self
            .frame
            .cached_version
            .ok_or(FullEmission::NoCachedScene)?;
        if previous.1 != version.1 {
            return Err(FullEmission::ScaleChanged);
        }
        if previous.2 != version.2 || previous.3 != version.3 {
            return Err(FullEmission::ViewportChanged);
        }
        if previous.4 != version.4 {
            return Err(FullEmission::FontsChanged);
        }
        if self.frame.scroll_revision != self.tree.scroll_revision() {
            return Err(FullEmission::ScrollMoved);
        }
        let fragments = self.tree.emit_dirty_fragments()?;
        if !self.apply_pending_fills() {
            return Err(FullEmission::FillWithoutSlot);
        }
        for node in &fragments.nodes {
            if self
                .tree
                .get(*node)
                .is_some_and(|record| matches!(record.kind, NodeKind::Text(_)))
            {
                self.sync_text_runs_for(Some(*node));
                self.mark_background_node_dirty(*node);
            }
        }
        let expected = fragments
            .nodes
            .iter()
            .map(|node| self.fragments.slots.get(node).map_or(0, Vec::len))
            .sum::<usize>();
        let structure_changed = self.frame.scene_structure != Some(self.tree.structure_epoch());
        let root_nodes = (structure_changed || fragments.items.len() != expected).then(|| {
            fragments
                .roots
                .iter()
                .map(|(_, range)| {
                    fragments.items[range.clone()]
                        .iter()
                        .map(|(node, _)| *node)
                        .collect::<HashSet<_>>()
                })
                .collect::<Vec<_>>()
        });
        let items = self.key_tree_items(fragments.items);
        if structure_changed
            || items.len() != expected
            || items
                .iter()
                .any(|(key, _)| !self.frame.scene_map.contains_key(key))
        {
            let root_nodes = root_nodes.ok_or(FullEmission::NodeNotInScene)?;
            let mut replacements = Vec::new();
            for ((root, _), nodes) in fragments.roots.iter().zip(&root_nodes) {
                let range = self
                    .fragments
                    .spans
                    .get(root)
                    .cloned()
                    .ok_or(FullEmission::NodeNotInScene)?;
                let replacement: Vec<_> = items
                    .iter()
                    .filter(|(key, _)| nodes.contains(&key.node()))
                    .cloned()
                    .collect();
                replacements.push((range, replacement));
            }
            replacements.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
            for pair in replacements.windows(2) {
                if pair[1].0.end > pair[0].0.start {
                    return Err(FullEmission::SpansOverlap);
                }
            }
            for (range, replacement) in replacements {
                let removed: HashSet<_> = self.frame.cached_scene[range.clone()]
                    .iter()
                    .map(|(key, _)| key.node())
                    .filter(|node| self.tree.get(*node).is_none())
                    .collect();
                for node in removed {
                    if let Some(entry) = self.text.entries.remove(&node) {
                        self.runs.lock().remove(entry.run);
                    }
                    self.evict_text_background(node);
                    self.text.native_paint_revisions.remove(&node);
                }
                self.frame.cached_scene.splice(range, replacement);
            }
            self.work.scene_entries_touched += self.frame.cached_scene.len();
            let unwrapped = std::mem::take(&mut self.frame.cached_scene)
                .into_iter()
                .filter(|(key, _)| !key.wraps_motion())
                .collect();
            self.frame.cached_scene = self.wrap_motion_groups(unwrapped);
            self.index_fragments();
            self.text.nodes = self
                .frame
                .cached_scene
                .iter()
                .filter_map(|(key, item)| {
                    matches!(item, DisplayItem::Text { .. }).then_some(key.node())
                })
                .collect();
            self.rebuild_cached_background_nodes();
            self.frame.scene_structure = Some(self.tree.structure_epoch());
            self.frame.cached_version = Some(version);
            self.work.frame.tree_scene_ops_emitted += items.len();
            self.frame.patched_topology = true;
            for (key, _) in &items {
                self.tree
                    .trace_work(key.node(), aqua_ui::program::WorkStage::ScenePatched);
            }
            return Ok(());
        }
        for (key, item) in &items {
            let Some(slot) = self.fragments.slots.get(&key.node()).and_then(|slots| {
                slots
                    .iter()
                    .copied()
                    .find(|index| self.frame.cached_scene[*index].0 == *key)
            }) else {
                return Err(FullEmission::NodeNotInScene);
            };
            self.frame.cached_scene[slot].1 = item.clone();
            self.frame
                .scene
                .update(self.frame.scene_map[key], item.clone());
            self.tree
                .trace_work(key.node(), aqua_ui::program::WorkStage::ScenePatched);
        }
        self.work.frame.tree_scene_ops_emitted += items.len();
        self.work.frame.scene_items_reconciled += items.len();
        self.frame.cached_version = Some(version);
        self.work.scene_entries_touched += items.len();
        Ok(())
    }
}
