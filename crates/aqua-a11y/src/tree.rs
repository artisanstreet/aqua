use std::collections::HashMap;

use accesskit::{
    Action, ActionData, Affine, Live, Node, NodeId as AkNodeId, Rect as AkRect, Role as AkRole,
    TextDirection, TextPosition, TextSelection, TreeId, TreeInfo, TreeUpdate,
};
use aqua_core::{LiveRegion, NodeId, Point, Rect, Role as CoreRole};
use aqua_protocol::{A11yActionData, A11yActionRequest, A11yNode, A11yText};

use crate::action::translate_action_request;

pub fn pack_node_id(id: NodeId) -> AkNodeId {
    let raw = id.raw();
    AkNodeId(((u64::from(raw.index) << 32) | u64::from(raw.generation)) as accesskit::NodeIdContent)
}

pub fn unpack_node_id(id: AkNodeId) -> NodeId {
    let v = id.0;
    NodeId::from_raw(aqua_core::id::RawId {
        index: (v >> 32) as u32,
        generation: (v & 0xFFFF_FFFF) as u32,
    })
}

pub fn map_role(role: &CoreRole) -> AkRole {
    match role {
        CoreRole::Text => AkRole::Label,
        CoreRole::PasswordField => AkRole::PasswordInput,
        CoreRole::ComboBox => AkRole::ComboBox,
        CoreRole::Option => AkRole::ListBoxOption,
        CoreRole::Separator => AkRole::Splitter,
        CoreRole::Tooltip => AkRole::Tooltip,
        CoreRole::Group => AkRole::Group,
        CoreRole::Button => AkRole::Button,
        CoreRole::Checkbox => AkRole::CheckBox,
        CoreRole::Switch => AkRole::Switch,
        CoreRole::RadioButton => AkRole::RadioButton,
        CoreRole::TextField => AkRole::TextInput,
        CoreRole::TextArea => AkRole::MultilineTextInput,
        CoreRole::Heading(_) => AkRole::Heading,
        CoreRole::List => AkRole::List,
        CoreRole::ListBox => AkRole::ListBox,
        CoreRole::RadioGroup => AkRole::RadioGroup,
        CoreRole::ListItem => AkRole::ListItem,
        CoreRole::Tree => AkRole::Tree,
        CoreRole::TreeItem => AkRole::TreeItem,
        CoreRole::Table => AkRole::Table,
        CoreRole::Row => AkRole::Row,
        CoreRole::ColumnHeader => AkRole::ColumnHeader,
        CoreRole::Cell => AkRole::Cell,
        CoreRole::Slider => AkRole::Slider,
        CoreRole::ProgressIndicator => AkRole::ProgressIndicator,
        CoreRole::TabList => AkRole::TabList,
        CoreRole::Tab => AkRole::Tab,
        CoreRole::Image => AkRole::Image,
        CoreRole::ScrollRegion => AkRole::ScrollView,
        CoreRole::Dialog => AkRole::Dialog,
        CoreRole::Menu => AkRole::Menu,
        CoreRole::MenuItem => AkRole::MenuItem,
        CoreRole::Link => AkRole::Link,
    }
}

pub(crate) fn space_origin(item: &A11yNode) -> Point {
    let corner = item.bounds.map_or(Point::ZERO, |bounds| bounds.origin());
    Point::new(corner.x - item.scroll.x, corner.y - item.scroll.y)
}

pub(crate) fn compute_parent_origins(items: &[A11yNode]) -> HashMap<NodeId, Point> {
    let mut parents = HashMap::with_capacity(items.len());
    for item in items {
        if item.children.is_empty() {
            continue;
        }
        let origin = space_origin(item);
        for child in &item.children {
            parents.insert(*child, origin);
        }
    }
    parents
}

pub fn build_tree_update(root: NodeId, focus: NodeId, items: &[A11yNode]) -> TreeUpdate {
    A11yTree::default().build(root, focus, items)
}

fn build_base_node(item: &A11yNode, parent_origin: Point, items: &[A11yNode]) -> (AkNodeId, Node) {
    let id = pack_node_id(item.semantic.node);
    let mut node = Node::new(map_role(&item.semantic.role));
    if item.semantic.role == CoreRole::ScrollRegion {
        node.set_clips_children();
    }
    let range = item.semantic.numeric_range.filter(|range| {
        range.min.is_finite()
            && range.max.is_finite()
            && range.min <= range.max
            && range.value.is_finite()
            && range.step.is_finite()
            && range.step > 0.0
    });
    if !item.semantic.disabled {
        match item.semantic.role {
            CoreRole::Button
            | CoreRole::Link
            | CoreRole::Checkbox
            | CoreRole::Switch
            | CoreRole::RadioButton
            | CoreRole::Tab
            | CoreRole::MenuItem
            | CoreRole::Option
            | CoreRole::TreeItem => {
                node.add_action(Action::Click);
                node.add_action(Action::Focus);
            }
            CoreRole::ComboBox => {
                node.add_action(Action::Click);
                node.add_action(Action::Focus);
                node.add_action(Action::Expand);
                node.add_action(Action::Collapse);
            }
            CoreRole::Slider | CoreRole::Separator if range.is_some() => {
                node.add_action(Action::Focus);
                node.add_action(Action::SetValue);
                node.add_action(Action::Increment);
                node.add_action(Action::Decrement);
            }
            CoreRole::TextField | CoreRole::TextArea | CoreRole::PasswordField => {
                node.add_action(Action::Focus);
                node.add_action(Action::SetValue);
                node.add_action(Action::ReplaceSelectedText);
            }
            _ => {}
        }
        if item.semantic.focusable {
            node.add_action(Action::Focus);
        }
        if item.semantic.bounds.is_some() {
            node.add_action(Action::ScrollIntoView);
        }
        if item.semantic.expanded.is_some() {
            node.add_action(Action::Expand);
            node.add_action(Action::Collapse);
        }
        if item.semantic.context_menu {
            node.add_action(Action::ShowContextMenu);
        }
    }
    if let Some(scroll) = item.semantic.scroll {
        node.set_scroll_x(scroll.x);
        node.set_scroll_x_min(0.0);
        node.set_scroll_x_max(scroll.x_max);
        node.set_scroll_y(scroll.y);
        node.set_scroll_y_min(0.0);
        node.set_scroll_y_max(scroll.y_max);
        if scroll.y_max > 0.0 {
            node.add_action(Action::ScrollUp);
            node.add_action(Action::ScrollDown);
        }
        if scroll.x_max > 0.0 {
            node.add_action(Action::ScrollLeft);
            node.add_action(Action::ScrollRight);
        }
        node.add_action(Action::SetScrollOffset);
    }
    match item.semantic.live {
        Some(LiveRegion::Polite) => node.set_live(Live::Polite),
        Some(LiveRegion::Assertive) => node.set_live(Live::Assertive),
        None => {}
    }
    if item.semantic.busy {
        node.set_busy();
    }
    if item.semantic.modal {
        node.set_modal();
    }
    if let Some(language) = &item.semantic.language {
        node.set_language(language.clone());
    }
    if let Some(active) = item.semantic.active_descendant {
        node.set_active_descendant(pack_node_id(active));
    }
    if !item.semantic.label.is_empty() {
        node.set_label(item.semantic.label.clone());
    }
    if let Some(description) = &item.semantic.description {
        node.set_description(description.clone());
    }
    let descriptions: Vec<_> = item
        .semantic
        .described_by
        .iter()
        .filter(|id| items.iter().any(|node| node.semantic.node == **id))
        .map(|id| pack_node_id(*id))
        .collect();
    if !descriptions.is_empty() {
        node.set_described_by(descriptions);
    }
    if item.semantic.disabled {
        node.set_disabled();
    }
    if let Some(checked) = item.semantic.checked {
        node.set_toggled(checked.into());
    } else if matches!(item.semantic.role, CoreRole::Switch | CoreRole::RadioButton) {
        node.set_toggled(item.semantic.selected.into());
    } else if item.semantic.selected {
        node.set_selected(true);
    }
    if let Some(level) = item.semantic.level.and_then(|level| level.checked_sub(1)) {
        node.set_level(level);
    }
    if let Some(expanded) = item.semantic.expanded {
        node.set_expanded(expanded);
    }
    if let Some(range) = range {
        node.set_min_numeric_value(range.min);
        node.set_max_numeric_value(range.max);
        node.set_numeric_value(range.value.clamp(range.min, range.max));
        node.set_numeric_value_step(range.step);
    }
    match (&item.semantic.value_text, &item.semantic.role) {
        (Some(value), _) => node.set_value(value.clone()),
        (None, CoreRole::Text) if !item.semantic.label.is_empty() => {
            node.set_value(item.semantic.label.clone())
        }
        _ => {}
    }
    if let Some(collection) = item.semantic.collection {
        if let Some(count) = collection.row_count {
            node.set_row_count(count);
        }
        if let Some(count) = collection.column_count {
            node.set_column_count(count);
        }
        if let Some(index) = collection.row_index {
            node.set_row_index(index);
        }
        if let Some(index) = collection.column_index {
            node.set_column_index(index);
        }
        if let Some(count) = collection.set_size {
            node.set_size_of_set(count);
        }
        if let Some(index) = collection.position_in_set.and_then(|n| n.checked_sub(1)) {
            node.set_position_in_set(index);
        }
    }
    let origin = space_origin(item);
    let r = item
        .bounds
        .unwrap_or(Rect::ZERO)
        .translate(-origin.x, -origin.y);
    node.set_bounds(AkRect {
        x0: f64::from(r.x),
        y0: f64::from(r.y),
        x1: f64::from(r.right()),
        y1: f64::from(r.bottom()),
    });
    let shift = (
        f64::from(origin.x - parent_origin.x),
        f64::from(origin.y - parent_origin.y),
    );
    if shift != (0.0, 0.0) {
        node.set_transform(Affine::translate(shift));
    }
    node.set_children(
        item.children
            .iter()
            .map(|c| pack_node_id(*c))
            .collect::<Vec<_>>(),
    );
    (id, node)
}

pub(crate) fn build_base_tree_update(
    root: NodeId,
    focus: NodeId,
    items: &[A11yNode],
) -> TreeUpdate {
    let mut nodes = Vec::with_capacity(items.len());
    let mut focus_id = pack_node_id(root);
    let parents = compute_parent_origins(items);
    for item in items {
        let parent_origin = parents
            .get(&item.semantic.node)
            .copied()
            .unwrap_or_default();
        let (id, node) = build_base_node(item, parent_origin, items);
        if item.semantic.focused || item.semantic.node == focus {
            focus_id = id;
        }
        nodes.push((id, node));
    }
    TreeUpdate {
        nodes,
        tree: Some(TreeInfo::new(pack_node_id(root))),
        tree_id: TreeId::ROOT,
        focus: focus_id,
    }
}

#[derive(Default)]
pub struct A11yTree {
    next_run: u32,
    ids: HashMap<(NodeId, usize), AkNodeId>,
    runs: HashMap<AkNodeId, RunAddress>,
    links: HashMap<AkNodeId, (NodeId, usize)>,
    owner_text: HashMap<NodeId, OwnerTextIds>,
}

const LINK_SLOT: usize = 1 << 31;
const SYNTHETIC_INDEX: u32 = u32::MAX;
const FRAME_SERIAL: u32 = u32::MAX;
pub(crate) const FRAME_NODE: AkNodeId = synthetic_id(FRAME_SERIAL);

const fn synthetic_id(serial: u32) -> AkNodeId {
    AkNodeId((((SYNTHETIC_INDEX as u64) << 32) | serial as u64) as accesskit::NodeIdContent)
}

struct RunAddress {
    owner: NodeId,
    byte_offsets: Vec<usize>,
}

struct OwnerTextIds {
    run_slots: usize,
    link_slots: usize,
    run_ids: Vec<AkNodeId>,
    link_ids: Vec<AkNodeId>,
}

impl A11yTree {
    pub fn build(&mut self, root: NodeId, focus: NodeId, items: &[A11yNode]) -> TreeUpdate {
        let mut update = build_base_tree_update(root, focus, items);
        let extra: usize = items
            .iter()
            .filter_map(|item| item.text.as_ref())
            .map(|text| text.runs.len() + text.links.len())
            .sum();
        update.nodes.reserve(extra);
        let live_counts: HashMap<NodeId, (usize, usize)> = items
            .iter()
            .filter_map(|item| {
                item.text
                    .as_ref()
                    .map(|text| (item.semantic.node, (text.runs.len(), text.links.len())))
            })
            .collect();
        self.ids.retain(|&(owner, slot), _| {
            live_counts.get(&owner).is_some_and(|&(runs, links)| {
                if slot >= LINK_SLOT {
                    slot - LINK_SLOT < links
                } else {
                    slot < runs
                }
            })
        });
        self.runs.clear();
        self.links.clear();
        self.owner_text.clear();
        for (item_index, item) in items.iter().enumerate() {
            let Some(text) = &item.text else { continue };
            let owner_text = self.build_text_children(item, text, &mut update.nodes);
            if update.focus == pack_node_id(item.semantic.node)
                && let Some((link_index, _)) =
                    text.links.iter().enumerate().find(|(_, link)| link.focused)
            {
                update.focus = owner_text.link_ids[link_index];
            }
            let (parent_id, parent) = &mut update.nodes[item_index];
            debug_assert_eq!(*parent_id, pack_node_id(item.semantic.node));
            self.attach_text_to_parent(item, text, &owner_text, parent);
            self.owner_text.insert(item.semantic.node, owner_text);
        }
        update
    }

    pub(crate) fn remove_owners(&mut self, owners: &[NodeId], removed_ak_ids: &mut Vec<AkNodeId>) {
        for &owner in owners {
            removed_ak_ids.push(pack_node_id(owner));
            if let Some(prev) = self.owner_text.remove(&owner) {
                for slot in 0..prev.run_slots {
                    self.ids.remove(&(owner, slot));
                }
                for slot in 0..prev.link_slots {
                    self.ids.remove(&(owner, LINK_SLOT + slot));
                }
                for id in prev.run_ids {
                    self.runs.remove(&id);
                    removed_ak_ids.push(id);
                }
                for id in prev.link_ids {
                    self.links.remove(&id);
                    removed_ak_ids.push(id);
                }
            }
        }
    }

    pub(crate) fn update_dirty(
        &mut self,
        items: &[A11yNode],
        dirty_items: &[(usize, bool)],
        parent_origins: &HashMap<NodeId, Point>,
        removed_ak_ids: &mut Vec<AkNodeId>,
    ) -> Vec<(AkNodeId, Node)> {
        let extra: usize = dirty_items
            .iter()
            .filter(|(_, input_changed)| *input_changed)
            .filter_map(|(idx, _)| items[*idx].text.as_ref())
            .map(|text| text.runs.len() + text.links.len())
            .sum();
        let mut nodes = Vec::with_capacity(dirty_items.len() + extra);
        for &(item_index, _) in dirty_items {
            let item = &items[item_index];
            let parent_origin = parent_origins
                .get(&item.semantic.node)
                .copied()
                .unwrap_or_default();
            nodes.push(build_base_node(item, parent_origin, items));
        }
        for (dirty_pos, &(item_index, input_changed)) in dirty_items.iter().enumerate() {
            let item = &items[item_index];
            let owner = item.semantic.node;
            if !input_changed {
                if let Some(text) = &item.text
                    && let Some(owner_text) = self.owner_text.get(&owner)
                {
                    let (_, parent) = &mut nodes[dirty_pos];
                    self.attach_text_to_parent(item, text, owner_text, parent);
                }
                continue;
            }
            let prev = self.owner_text.remove(&owner);
            let (new_run_slots, new_link_slots) = item
                .text
                .as_ref()
                .map_or((0, 0), |text| (text.runs.len(), text.links.len()));
            if let Some(prev_ref) = &prev {
                for slot in new_run_slots..prev_ref.run_slots {
                    self.ids.remove(&(owner, slot));
                }
                for slot in new_link_slots..prev_ref.link_slots {
                    self.ids.remove(&(owner, LINK_SLOT + slot));
                }
                for &id in &prev_ref.run_ids {
                    self.runs.remove(&id);
                }
                for &id in &prev_ref.link_ids {
                    self.links.remove(&id);
                }
            }
            if let Some(text) = &item.text {
                let owner_text = self.build_text_children(item, text, &mut nodes);
                let (_, parent) = &mut nodes[dirty_pos];
                self.attach_text_to_parent(item, text, &owner_text, parent);
                if let Some(prev) = prev {
                    for id in prev.run_ids {
                        if !owner_text.run_ids.contains(&id) {
                            removed_ak_ids.push(id);
                        }
                    }
                    for id in prev.link_ids {
                        if !owner_text.link_ids.contains(&id) {
                            removed_ak_ids.push(id);
                        }
                    }
                }
                self.owner_text.insert(owner, owner_text);
            } else if let Some(prev) = prev {
                removed_ak_ids.extend(prev.run_ids);
                removed_ak_ids.extend(prev.link_ids);
            }
        }
        nodes
    }

    pub(crate) fn resolve_focus(
        &self,
        root: NodeId,
        items: &[A11yNode],
        focus_owner: Option<usize>,
        root_idx: Option<usize>,
    ) -> AkNodeId {
        let mut focus_id = focus_owner
            .map(|idx| pack_node_id(items[idx].semantic.node))
            .unwrap_or_else(|| pack_node_id(root));
        if let Some(idx) = focus_owner.or(root_idx) {
            let item = &items[idx];
            if let Some(text) = &item.text
                && let Some((link_index, _)) =
                    text.links.iter().enumerate().find(|(_, link)| link.focused)
                && let Some(&link_id) = self.ids.get(&(item.semantic.node, LINK_SLOT + link_index))
            {
                focus_id = link_id;
            }
        }
        focus_id
    }

    fn build_text_children(
        &mut self,
        item: &A11yNode,
        text: &A11yText,
        out_nodes: &mut Vec<(AkNodeId, Node)>,
    ) -> OwnerTextIds {
        let owner = item.semantic.node;
        let origin = space_origin(item);
        let mut run_ids = Vec::with_capacity(text.runs.len());
        for (index, placement) in text.runs.iter().enumerate() {
            let run = &placement.content;
            let id = self.text_id(owner, index);
            let mut bytes = run.byte_start;
            let mut offsets = Vec::with_capacity(run.character_lengths.len() + 1);
            offsets.push(bytes);
            for length in &run.character_lengths {
                bytes += usize::from(*length);
                offsets.push(bytes);
            }
            if bytes - run.byte_start != run.text.len() {
                continue;
            }
            let mut node = Node::new(AkRole::TextRun);
            node.set_value(run.text.clone());
            node.set_character_lengths(run.character_lengths.clone());
            node.set_word_starts(run.word_starts.clone());
            node.set_text_direction(if run.rtl {
                TextDirection::RightToLeft
            } else {
                TextDirection::LeftToRight
            });
            let bounds = placement.bounds.translate(-origin.x, -origin.y);
            node.set_bounds(accesskit::Rect {
                x0: f64::from(bounds.x),
                y0: f64::from(bounds.y),
                x1: f64::from(bounds.right()),
                y1: f64::from(bounds.bottom()),
            });
            if run.character_positions.len() == run.character_lengths.len()
                && run.character_widths.len() == run.character_lengths.len()
            {
                node.set_character_positions(run.character_positions.clone());
                node.set_character_widths(run.character_widths.clone());
            }
            self.runs.insert(
                id,
                RunAddress {
                    owner,
                    byte_offsets: offsets,
                },
            );
            run_ids.push(id);
            out_nodes.push((id, node));
        }
        let mut link_ids = Vec::with_capacity(text.links.len());
        for (index, link) in text.links.iter().enumerate() {
            let id = self.text_id(owner, LINK_SLOT + index);
            let mut node = Node::new(AkRole::Link);
            node.set_label(link.label.clone());
            let bounds = link.bounds.translate(-origin.x, -origin.y);
            node.set_bounds(accesskit::Rect {
                x0: f64::from(bounds.x),
                y0: f64::from(bounds.y),
                x1: f64::from(bounds.right()),
                y1: f64::from(bounds.bottom()),
            });
            if !item.semantic.disabled {
                node.add_action(Action::Click);
                node.add_action(Action::Focus);
            }
            self.links.insert(id, (owner, index));
            link_ids.push(id);
            out_nodes.push((id, node));
        }
        OwnerTextIds {
            run_slots: text.runs.len(),
            link_slots: text.links.len(),
            run_ids,
            link_ids,
        }
    }

    fn attach_text_to_parent(
        &self,
        item: &A11yNode,
        text: &A11yText,
        owner_text: &OwnerTextIds,
        parent: &mut Node,
    ) {
        let selection = text.selection.and_then(|(anchor, focus)| {
            Some(TextSelection {
                anchor: self.position(&owner_text.run_ids, anchor)?,
                focus: self.position(&owner_text.run_ids, focus)?,
            })
        });
        let existing = parent.children();
        let mut children = Vec::with_capacity(
            existing.len() + owner_text.run_ids.len() + owner_text.link_ids.len(),
        );
        children.extend_from_slice(existing);
        children.extend_from_slice(&owner_text.run_ids);
        children.extend_from_slice(&owner_text.link_ids);
        parent.set_children(children);
        if text.selection_enabled && !item.semantic.disabled {
            parent.add_action(Action::SetTextSelection);
        }
        if let Some(selection) = selection {
            parent.set_text_selection(selection);
        }
    }

    fn text_id(&mut self, owner: NodeId, slot: usize) -> AkNodeId {
        *self.ids.entry((owner, slot)).or_insert_with(|| {
            let serial = self.next_run;
            assert!(
                serial < FRAME_SERIAL,
                "invariant: text run serials stay below the window frame serial {FRAME_SERIAL}"
            );
            self.next_run = serial + 1;
            synthetic_id(serial)
        })
    }

    fn position(&self, ids: &[AkNodeId], byte: usize) -> Option<TextPosition> {
        ids.iter().rev().find_map(|id| {
            let run = self.runs.get(id)?;
            if byte < *run.byte_offsets.first()? {
                return None;
            }
            let index = run
                .byte_offsets
                .partition_point(|offset| *offset <= byte)
                .saturating_sub(1);
            Some(TextPosition {
                node: *id,
                character_index: index.min(run.byte_offsets.len() - 1),
            })
        })
    }

    pub fn translate(&self, request: &accesskit::ActionRequest) -> Option<A11yActionRequest> {
        let mut translated = translate_action_request(request);
        if let Some((owner, index)) = self.links.get(&request.target_node) {
            translated.node = *owner;
            translated.data = A11yActionData::Custom(i32::try_from(*index).ok()?);
            return Some(translated);
        }
        match self.runs.get(&request.target_node) {
            Some(run) => translated.node = run.owner,
            None if request.target_node.0 >> 32 == u64::from(SYNTHETIC_INDEX) => return None,
            None => {}
        }
        if let Some(ActionData::SetTextSelection(selection)) = &request.data {
            let anchor = self.runs.get(&selection.anchor.node)?;
            let focus = self.runs.get(&selection.focus.node)?;
            let anchor_byte = *anchor.byte_offsets.get(selection.anchor.character_index)?;
            let focus_byte = *focus.byte_offsets.get(selection.focus.character_index)?;
            translated.data = A11yActionData::TextByteSelection {
                anchor_node: anchor.owner,
                anchor_byte,
                focus_node: focus.owner,
                focus_byte,
            };
        }
        Some(translated)
    }
}
