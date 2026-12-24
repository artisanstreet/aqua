use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use aqua_core::{CollectionSemantics, NodeId, Point, RawId, Role, Size};
use aqua_reactive::Origin;

use super::{bind_new, subtree_ids, MountError, View};
use crate::collection_runtime::{
    spacer_spec, CollectionAnchor, CollectionDescriptor, CollectionError, CollectionLayout,
    CollectionRevealAlignment, CollectionRole, CollectionRowRegistration, CollectionRowSources,
    CollectionState, CollectionWork, FollowMode, FollowState, HeightIntent, Revised, RowLease,
};
use crate::element::{lower_specs_in, splice_top_level, Element, Key, LowerError, TypoChain};
use crate::layout::TextMeasurer;
use crate::style::{Axis, Extent, LayoutStyle, Length, Offset, Paint};
use crate::tree::{BodyFrame, BoxContent, NodeKind, NodeSpec, RowStand, ScrollContent, UiTree};
use crate::virtualization::RowRange;

struct MountedRow {
    node: NodeId,
    slot: Option<NodeId>,
    revision: Option<u64>,
    margins: (f32, f32),
    role: Option<Role>,
    placed: Option<Placement>,
    stale: bool,
    _lease: Option<RowLease>,
}

impl MountedRow {
    fn outer(&self) -> NodeId {
        self.slot.unwrap_or(self.node)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Placement {
    index: usize,
    total: usize,
    columns: usize,
}

struct RetainedHeader {
    role: Option<Role>,
    nodes: Vec<NodeId>,
}

#[derive(Clone, Copy, PartialEq)]
struct RealizedInputs {
    frame: Option<BodyFrame>,
    viewport: Size,
    scroll: (f32, f32),
    pin: Option<u64>,
    structure: u64,
}

pub(super) struct CollectionMount {
    container: NodeId,
    state: CollectionState,
    typo: TypoChain,
    header: Option<RetainedHeader>,
    rows: HashMap<u64, MountedRow>,
    departing: HashMap<u64, MountedRow>,
    spacers: Vec<NodeId>,
    probe: Option<NodeId>,
    probe_width: f32,
    built_plan: CollectionLayout,
    pin: Option<u64>,
    last_tree_scroll: Point,
    leads_from_layout: bool,
    realized: Option<RealizedInputs>,
    rows_built: u64,
    rows_measured: u64,
    counted: SourceReads,
}

#[derive(Clone, Copy, Default)]
struct SourceReads {
    keys: u64,
    comparisons: usize,
}

#[derive(Default)]
struct Learned {
    frames: HashSet<(RawId, Option<[u32; 3]>)>,
    heights: HashSet<(RawId, u64, u32)>,
    scrolls: HashSet<(RawId, u32)>,
    windows: HashSet<(RawId, usize, usize)>,
    realized: HashSet<RawId>,
}

impl Learned {
    fn frame(&mut self, mount: RawId, frame: Option<BodyFrame>) -> bool {
        let seen = frame.map(|frame| {
            [
                frame.outer.w.to_bits(),
                frame.outer.h.to_bits(),
                frame.content_width.to_bits(),
            ]
        });
        self.frames.insert((mount, seen))
    }
}

struct Fill {
    stand: Option<RowStand>,
    fresh: Vec<u64>,
    registration: CollectionRowRegistration,
}

type Register<'a> = &'a mut dyn FnMut(CollectionRowRegistration) -> Result<(), String>;

fn visible_height(frame: Option<BodyFrame>, viewport: Size, total: f64) -> f32 {
    match frame.map(|frame| frame.outer.h) {
        Some(height)
            if height.is_finite()
                && height > 0.0
                && height < viewport.h
                && f64::from(height) < total =>
        {
            height
        }
        _ => viewport.h.max(0.0),
    }
}

fn fixed_extent(px: f32) -> Extent {
    Extent::Length(Length::Px(px))
}

fn vertical_row_margins(index: usize, spec: &NodeSpec) -> Result<(f32, f32), String> {
    let fixed = |edge: &str, offset: Offset| match offset {
        Offset::Px(v) if v.is_finite() => Ok(v),
        other => Err(format!(
            "collection row {index} {edge} margin must be finite px, got {other:?}"
        )),
    };
    Ok((
        fixed("top", spec.style.margin.top)?,
        fixed("bottom", spec.style.margin.bottom)?,
    ))
}

fn same_callback<F: ?Sized>(previous: &Option<Rc<F>>, next: &Option<Rc<F>>) -> bool {
    match (previous, next) {
        (Some(previous), Some(next)) => Rc::ptr_eq(previous, next),
        (None, None) => true,
        _ => false,
    }
}

fn same_policy(previous: &CollectionDescriptor, next: &CollectionDescriptor) -> bool {
    previous.virtualized == next.virtualized
        && previous.estimated_row_height.to_bits() == next.estimated_row_height.to_bits()
        && previous.overscan == next.overscan
        && previous.overscan_pixels == next.overscan_pixels
        && previous.fixed_row_height == next.fixed_row_height
        && previous.measured_uniform_rows == next.measured_uniform_rows
        && previous.width_probe == next.width_probe
        && previous.styles == next.styles
}

fn same_snapshot(state: &CollectionState, next: &CollectionDescriptor) -> bool {
    let previous = state.descriptor();
    Rc::ptr_eq(&previous.source, &next.source)
        && state.snapshot() == next.source.snapshot()
        && same_policy(previous, next)
        && same_callback(&previous.on_viewport, &next.on_viewport)
        && same_callback(&previous.initial_height, &next.initial_height)
}

fn generated(origin: Origin, mut spec: NodeSpec) -> NodeSpec {
    spec.origin = origin;
    spec
}

fn table_host_specs(origin: Origin) -> Vec<NodeSpec> {
    use taffy::style::{AlignItems, AlignSelf};

    let clip_style = LayoutStyle {
        flex_shrink: 0.0,
        align_self: Some(AlignSelf::STRETCH),
        ..Default::default()
    };
    let clip_paint = Paint {
        clip: true,
        ..Default::default()
    };
    let mut clip = NodeSpec::new(
        NodeKind::Box(BoxContent::new(clip_paint.clone())),
        clip_style,
    );
    clip.paint = clip_paint;
    clip.collection_managed = true;
    let body_style = LayoutStyle {
        axis: Axis::Column,
        align: AlignItems::FLEX_START,
        flex_grow: 1.0,
        min_height: Length::Px(0.0),
        ..Default::default()
    };
    let mut body = NodeSpec::new(
        NodeKind::Scroll(ScrollContent {
            offset: Point::ZERO,
        }),
        body_style,
    );
    body.collection_managed = true;
    vec![generated(origin, clip), generated(origin, body)]
}

fn slot_spec() -> NodeSpec {
    let paint = Paint {
        clip: true,
        ..Default::default()
    };
    let mut slot = NodeSpec::new(
        NodeKind::Box(BoxContent::new(paint.clone())),
        LayoutStyle {
            axis: Axis::Column,
            flex_shrink: 0.0,
            ..Default::default()
        },
    );
    slot.paint = paint;
    slot
}

fn restyle(tree: &mut UiTree, node: NodeId, change: impl FnOnce(&mut LayoutStyle)) {
    if let Some(record) = tree.get(node) {
        let mut style = record.style.clone();
        change(&mut style);
        tree.set_style(node, style);
    }
}

fn set_coordinates(tree: &mut UiTree, node: NodeId, role: Role, collection: CollectionSemantics) {
    if let Some(record) = tree.get(node) {
        let mut semantics = record.semantics.clone();
        semantics.role = role;
        semantics.collection = Some(Box::new(collection));
        tree.set_semantics(node, semantics);
    }
}

fn place_in_list(tree: &mut UiTree, node: NodeId, role: Option<Role>, placement: Placement) {
    set_coordinates(
        tree,
        node,
        role.unwrap_or(Role::ListItem),
        CollectionSemantics {
            set_size: Some(placement.total),
            position_in_set: Some(placement.index + 1),
            ..Default::default()
        },
    );
}

fn place_cells(tree: &mut UiTree, row: NodeId, role: Role, coordinates: CollectionSemantics) {
    let cells = tree
        .get(row)
        .expect("invariant: a row being described is in the tree")
        .children
        .clone();
    for (column, cell) in cells.into_iter().enumerate() {
        set_coordinates(
            tree,
            cell,
            role,
            CollectionSemantics {
                column_index: Some(column),
                ..coordinates
            },
        );
    }
}

fn place_in_table(tree: &mut UiTree, node: NodeId, role: Option<Role>, placement: Placement) {
    let coordinates = CollectionSemantics {
        row_count: Some(placement.total),
        column_count: Some(placement.columns),
        row_index: Some(placement.index),
        ..Default::default()
    };
    set_coordinates(tree, node, role.unwrap_or(Role::Row), coordinates);
    place_cells(tree, node, Role::Cell, coordinates);
}

impl CollectionMount {
    fn origin(&self) -> Origin {
        self.state.descriptor().origin
    }

    fn role(&self) -> CollectionRole {
        self.state.descriptor().source.role()
    }

    fn body(&self, tree: &UiTree) -> Option<NodeId> {
        match self.role() {
            CollectionRole::List => tree.get(self.container).map(|_| self.container),
            CollectionRole::Table => match tree.get(self.container)?.children.as_slice() {
                [_, body] => Some(*body),
                _ => None,
            },
        }
    }

    fn hosts(&mut self, tree: &mut UiTree) -> Option<(NodeId, Option<NodeId>)> {
        let children = &tree.get(self.container)?.children;
        match (self.role(), children.as_slice()) {
            (CollectionRole::List, _) => Some((self.container, None)),
            (CollectionRole::Table, [clip, body]) => Some((*body, Some(*clip))),
            (CollectionRole::Table, _) => {
                self.header = None;
                match tree
                    .sync_children(self.container, table_host_specs(self.origin()))
                    .as_slice()
                {
                    [clip, body] => Some((*body, Some(*clip))),
                    hosts => unreachable!(
                        "invariant: table {:?} mounts a header clip and a body, got {hosts:?}",
                        self.container
                    ),
                }
            }
        }
    }

    fn ingest_scroll(&mut self, tree: &UiTree) {
        let Some((body, offset)) = self
            .body(tree)
            .and_then(|body| Some((body, tree.scroll_offset(body)?)))
        else {
            return;
        };
        if offset == self.last_tree_scroll {
            return;
        }
        let limit = tree.scroll_limit(body);
        let clamped = self.last_tree_scroll.y > limit.y && offset.y == limit.y;
        let y = if clamped {
            self.state.scroll().1
        } else {
            offset.y
        };
        self.state.set_scroll(offset.x, y);
        self.last_tree_scroll = offset;
    }

    fn write_scroll(&mut self, tree: &mut UiTree, body: NodeId, y: f32) {
        tree.scroll_to(body, Point::new(self.state.scroll().0, y));
        if let Some(offset) = tree.scroll_offset(body) {
            self.last_tree_scroll = offset;
        }
    }

    fn requires_geometry(&self, resized: bool) -> bool {
        self.realized.is_none() || (resized && self.state.descriptor().source.width_sensitive())
    }

    fn count_reads(&mut self, tree: &UiTree) {
        let total = SourceReads {
            keys: self.state.keys_read(),
            comparisons: self.state.items_compared(),
        };
        let before = std::mem::replace(&mut self.counted, total);
        tree.count_work(|work| {
            work.keys_read += (total.keys - before.keys) as usize;
            work.items_compared += total.comparisons - before.comparisons;
        });
    }

    fn adopt(
        &mut self,
        tree: &UiTree,
        desc: CollectionDescriptor,
        typo: TypoChain,
    ) -> Result<(), LowerError> {
        let previous = self.state.descriptor();
        let restyled = self.typo != typo
            || previous.virtualized != desc.virtualized
            || previous.fixed_row_height != desc.fixed_row_height
            || (desc.fixed_row_height
                && previous.estimated_row_height != desc.estimated_row_height);
        let revised = self.state.adopt(desc).map_err(LowerError::Collection)?;
        let source = Rc::clone(&self.state.descriptor().source);
        for (key, mut row) in std::mem::take(&mut self.rows) {
            let Some(index) = self.state.index_of(key) else {
                self.departing.insert(key, row);
                continue;
            };
            let outdated = || {
                tree.count_work(|work| work.items_compared += 1);
                row.revision.is_none() || source.row_revision(index) != row.revision
            };
            row.stale |= restyled
                || match &revised {
                    Revised::Everything => true,
                    Revised::Unknown => outdated(),
                    Revised::Rows(rows) => rows.contains(&key) && outdated(),
                };
            self.rows.insert(key, row);
        }
        self.header = None;
        self.typo = typo;
        self.realized = None;
        Ok(())
    }

    fn forget_departed(&mut self, tree: &UiTree) {
        self.departing.retain(|_, row| tree.get(row.node).is_some());
    }

    fn adopt_plan(&mut self, width: f32) {
        if width <= 0.0 {
            return;
        }
        let source = Rc::clone(&self.state.descriptor().source);
        let plan = source.layout(width);
        let replaced = plan.column_widths != self.built_plan.column_widths
            || (source.width_sensitive()
                && source.width_class(plan.content_width)
                    != source.width_class(self.built_plan.content_width));
        self.built_plan = plan;
        if replaced {
            self.header = None;
            for row in self.rows.values_mut() {
                row.stale = true;
            }
        }
    }

    fn pin_focus(&mut self, tree: &UiTree, body: NodeId) {
        let pin = self.focused_row(tree, body);
        if self.pin != pin {
            self.pin = pin;
            self.state.set_pinned_key(pin);
        }
    }

    fn focused_row(&self, tree: &UiTree, body: NodeId) -> Option<u64> {
        let mut node = tree.focused()?;
        let mut inside = None;
        loop {
            let record = tree.get(node)?;
            match record.parent? {
                parent if parent == body => {
                    return record
                        .key
                        .or_else(|| tree.get(inside?)?.key)
                        .filter(|key| self.rows.contains_key(key));
                }
                parent => {
                    inside = Some(node);
                    node = parent;
                }
            }
        }
    }

    fn lacks(&mut self, tree: &UiTree, index: usize) -> Result<bool, String> {
        let key = self.state.key_at(index).map_err(|e| e.to_string())?;
        Ok(self
            .rows
            .get(&key)
            .is_none_or(|row| row.stale || tree.get(row.node).is_none()))
    }

    fn spacer(&mut self, tree: &mut UiTree, at: usize, height: f64) -> NodeId {
        let height = height as f32;
        match self
            .spacers
            .get(at)
            .copied()
            .filter(|node| tree.get(*node).is_some())
        {
            Some(node) => {
                restyle(tree, node, |style| style.height = fixed_extent(height));
                node
            }
            None => {
                let node = tree.build_row(generated(self.origin(), spacer_spec(height)));
                self.spacers.truncate(at);
                self.spacers.push(node);
                node
            }
        }
    }

    fn width_probe(&mut self, tree: &mut UiTree) -> Option<NodeId> {
        if self.probe_width <= 0.0 {
            self.probe = None;
            return None;
        }
        let node = match self.probe.filter(|node| tree.get(*node).is_some()) {
            Some(node) => node,
            None => tree.build_row(generated(self.origin(), spacer_spec(0.0))),
        };
        restyle(tree, node, |style| {
            style.width = fixed_extent(self.probe_width);
            style.align_self = Some(taffy::style::AlignSelf::FLEX_START);
        });
        self.probe = Some(node);
        self.probe
    }

    fn sync_row(&mut self, tree: &mut UiTree, body: NodeId, key: u64, index: usize) -> NodeId {
        let (shown, natural) = (self.state.shown(index), self.state.natural_stride(index));
        let gap = self.state.gap();
        let placement = Placement {
            index,
            total: self.state.len(),
            columns: self.built_plan.column_widths.len(),
        };
        let trailing = if index + 1 < placement.total {
            gap
        } else {
            0.0
        };
        let role = self.role();
        let origin = self.origin();
        let row = self
            .rows
            .get_mut(&key)
            .expect("invariant: a placed collection row is mounted");
        if shown < 1.0 {
            let slot = *row.slot.get_or_insert_with(|| {
                let slot = tree.build_row(generated(origin, slot_spec()));
                tree.adopt_child(slot, row.node);
                slot
            });
            restyle(tree, slot, |style| {
                style.height = fixed_extent((natural - f64::from(gap)) as f32 * shown);
                style.margin.bottom = Offset::Px(trailing * shown);
            });
        } else if row.slot.take().is_some() {
            tree.adopt_child(body, row.node);
        }
        let bottom = Offset::Px(row.margins.1 + if row.slot.is_some() { 0.0 } else { trailing });
        if tree
            .get(row.node)
            .is_some_and(|record| record.style.margin.bottom != bottom)
        {
            restyle(tree, row.node, |style| style.margin.bottom = bottom);
        }
        if row.placed != Some(placement) {
            row.placed = Some(placement);
            match role {
                CollectionRole::List => place_in_list(tree, row.node, row.role, placement),
                CollectionRole::Table => place_in_table(tree, row.node, row.role, placement),
            }
        }
        row.outer()
    }

    fn describe(&self, tree: &mut UiTree) {
        let total = self.state.len();
        match self.role() {
            CollectionRole::List => set_coordinates(
                tree,
                self.container,
                Role::List,
                CollectionSemantics {
                    set_size: Some(total),
                    ..Default::default()
                },
            ),
            CollectionRole::Table => {
                let coordinates = CollectionSemantics {
                    row_count: Some(total),
                    column_count: Some(self.built_plan.column_widths.len()),
                    ..Default::default()
                };
                set_coordinates(tree, self.container, Role::Table, coordinates);
                let Some(header) = &self.header else {
                    return;
                };
                for (position, node) in header.nodes.iter().enumerate() {
                    let role = match position {
                        0 => header.role.unwrap_or(Role::Row),
                        _ => Role::ColumnHeader,
                    };
                    set_coordinates(tree, *node, role, coordinates);
                    place_cells(tree, *node, Role::ColumnHeader, coordinates);
                }
            }
        }
    }

    fn mirror_header(&self, tree: &mut UiTree) {
        let Some(header) = &self.header else {
            return;
        };
        let left = Offset::Px(-self.state.scroll().0);
        for node in &header.nodes {
            restyle(tree, *node, |style| style.margin.left = left);
        }
    }

    fn inputs(&self, tree: &UiTree, body: NodeId, viewport: Size) -> RealizedInputs {
        RealizedInputs {
            frame: tree.body_frame(body),
            viewport,
            scroll: self.state.scroll(),
            pin: self.pin,
            structure: tree.structure_epoch(),
        }
    }

    fn learn_heights(&mut self, tree: &UiTree, learned: &mut Learned) -> bool {
        let raw = self.container.raw();
        let width = self.state.viewport_width().to_bits();
        let mut changed = false;
        for (key, row) in self.rows.iter().filter(|(_, row)| !row.stale) {
            let (Some(height), Some(index)) =
                (tree.laid_out_height(row.node), self.state.index_of(*key))
            else {
                continue;
            };
            let (top, bottom) = row.margins;
            if learned.heights.insert((raw, *key, width)) {
                changed |= self.state.note_measured(index, height, top, bottom);
            }
        }
        changed
    }

    fn align_origin(&mut self, tree: &UiTree, frame: BodyFrame) -> Result<(), CollectionError> {
        self.state.set_lead(f64::from(frame.lead));
        if let Some(index) = self.state.focus().filter(|_| !self.state.fits())
            && let Some(lead) = self.committed_lead(tree, frame, index)?
        {
            self.state.set_lead(lead);
        }
        Ok(())
    }

    fn committed_lead(
        &mut self,
        tree: &UiTree,
        frame: BodyFrame,
        index: usize,
    ) -> Result<Option<f64>, CollectionError> {
        let key = self.state.key_at(index)?;
        let committed = self.rows.get(&key).and_then(|row| {
            let top = f64::from(tree.rect(row.outer())?.y) - f64::from(frame.outer.y);
            let margin = if row.slot.is_some() {
                0.0
            } else {
                f64::from(row.margins.0)
            };
            Some(top - margin - self.state.exact_offset_of(index))
        });
        Ok(committed)
    }

    fn rest(&mut self, tree: &UiTree, learned: &mut Learned) -> Result<bool, CollectionError> {
        let raw = self.container.raw();
        if !learned.realized.contains(&raw) {
            return Ok(false);
        }
        let Some((body, offset)) = self
            .body(tree)
            .and_then(|body| Some((body, tree.scroll_offset(body)?)))
        else {
            return Ok(false);
        };
        let Some(frame) = tree.body_frame(body) else {
            return Ok(false);
        };
        if !self.state.is_following_tail() {
            self.rest_on_first_visible(tree, body, frame, f64::from(offset.y))?;
            if self.state.settle_following() {
                self.realized = None;
                return Ok(true);
            }
        }
        let (window, mounted) = (self.state.desired_window(), self.state.mounted());
        let covered = mounted.start <= window.start && window.end <= mounted.end;
        let uncovered = !covered && learned.windows.insert((raw, window.start, window.end));
        if uncovered {
            self.realized = None;
        } else if let Some(realized) = &mut self.realized {
            realized.scroll.1 = self.state.scroll().1;
        }
        Ok(uncovered)
    }

    fn rest_on_first_visible(
        &mut self,
        tree: &UiTree,
        body: NodeId,
        frame: BodyFrame,
        top: f64,
    ) -> Result<(), CollectionError> {
        let Some(mut index) = self.state.first_visible(top) else {
            return Ok(());
        };
        if !self.state.fits() {
            loop {
                if let Some(lead) = self.committed_lead(tree, frame, index)? {
                    self.state.set_lead(lead);
                }
                if !self.state.ends_above(index, top) {
                    break;
                }
                index += 1;
            }
            self.state.settle_limit(tree.scroll_limit(body).y);
        }
        self.state.rest_on(index, top);
        Ok(())
    }

    fn absorb(
        &mut self,
        tree: &mut UiTree,
        learned: &mut Learned,
    ) -> Result<bool, CollectionError> {
        let Some(body) = self.body(tree) else {
            return Ok(false);
        };
        let raw = self.container.raw();
        let frame = tree.body_frame(body);
        let mut again = learned.frame(raw, frame);
        again |= self.learn_heights(tree, learned);
        if let Some(frame) = frame
            && tree.scroll_offset(body).is_some()
        {
            self.align_origin(tree, frame)?;
            if !again {
                self.state.settle_limit(tree.scroll_limit(body).y);
            }
            self.state.settle_following();
            let goal = if self.state.at_end() {
                tree.scroll_limit(body).y
            } else {
                self.state.scroll().1
            };
            self.write_scroll(tree, body, goal);
            let reached = self.last_tree_scroll.y;
            if (reached - goal).abs() > 1.0 && learned.scrolls.insert((raw, reached.to_bits())) {
                self.state.set_scroll(self.last_tree_scroll.x, reached);
                again = true;
            }
        }
        if again {
            self.realized = None;
        }
        Ok(again)
    }
}

impl View {
    pub fn observe_collection_scrolls(&mut self, tree: &UiTree) {
        for mount in self.collections.values_mut() {
            if matches!(mount.state.follow_state(), FollowState::Tail { .. }) {
                mount.ingest_scroll(tree);
            }
        }
    }

    pub fn scroll_collection_to(
        &mut self,
        tree: &mut UiTree,
        container: NodeId,
        offset: Point,
    ) -> bool {
        let Some(mount) = self.collections.get_mut(&container.raw()) else {
            return false;
        };
        let Some(body) = mount.body(tree) else {
            return false;
        };
        if !offset.x.is_finite() || !offset.y.is_finite() {
            return false;
        }
        tree.scroll_to(body, offset);
        let Some(actual) = tree.scroll_offset(body) else {
            return false;
        };
        mount.state.scroll_to(actual.x, actual.y);
        mount.last_tree_scroll = actual;
        true
    }

    #[must_use]
    pub fn collection_follow_state(&self, container: NodeId) -> Option<FollowState> {
        Some(self.collections.get(&container.raw())?.state.follow_state())
    }

    pub fn set_collection_follow_mode(
        &mut self,
        tree: &mut UiTree,
        container: NodeId,
        mode: FollowMode,
    ) -> bool {
        self.steer_collection(tree, container, |state| {
            state.set_follow_mode(mode);
            true
        })
    }

    pub fn pause_collection_following_tail(
        &mut self,
        tree: &mut UiTree,
        container: NodeId,
    ) -> bool {
        self.steer_collection(tree, container, |state| {
            state.pause_following_tail();
            true
        })
    }

    #[must_use]
    pub fn collection_anchor(&self, container: NodeId) -> Option<CollectionAnchor> {
        self.collections.get(&container.raw())?.state.anchor()
    }

    pub fn set_collection_anchor(
        &mut self,
        tree: &mut UiTree,
        container: NodeId,
        anchor: CollectionAnchor,
    ) -> bool {
        self.steer_collection(tree, container, |state| state.anchor_to(anchor))
    }

    pub fn set_collection_row_height(
        &mut self,
        tree: &mut UiTree,
        container: NodeId,
        row: u64,
        intent: HeightIntent,
    ) -> bool {
        self.steer_collection(tree, container, |state| {
            state.set_height_intent(row, intent)
        })
    }

    fn steer_collection(
        &mut self,
        tree: &mut UiTree,
        container: NodeId,
        steer: impl FnOnce(&mut CollectionState) -> bool,
    ) -> bool {
        let Some(mount) = self.collections.get_mut(&container.raw()) else {
            return false;
        };
        if tree.get(container).is_none() {
            return false;
        }
        mount.ingest_scroll(tree);
        let steered = steer(&mut mount.state);
        if steered {
            mount.realized = None;
            tree.mark_layout_dirty(container);
        }
        steered
    }

    pub fn update_collection_item_height(
        &mut self,
        tree: &mut UiTree,
        collection_key: impl Into<Key>,
        index: usize,
        height: f32,
    ) -> bool {
        let nodes = self.collection_nodes_for_key(tree, &collection_key.into());
        let Some(container) = nodes.first() else {
            return false;
        };
        self.steer_collection(tree, *container, |state| {
            state.remember_height(index, height)
        })
    }

    #[must_use]
    pub fn collection_work(&self, container: NodeId) -> Option<CollectionWork> {
        let mount = self.collections.get(&container.raw())?;
        Some(CollectionWork {
            keys_read: mount.state.keys_read(),
            heights_written: mount.state.heights_written(),
            rows_built: mount.rows_built,
            rows_measured: mount.rows_measured,
        })
    }

    pub fn reveal_collection_item(
        &mut self,
        tree: &mut UiTree,
        collection_key: impl Into<Key>,
        index: usize,
    ) -> bool {
        self.reveal_collection_item_aligned(
            tree,
            collection_key,
            index,
            CollectionRevealAlignment::Nearest,
        )
    }

    pub fn reveal_collection_item_aligned(
        &mut self,
        tree: &mut UiTree,
        collection_key: impl Into<Key>,
        index: usize,
        alignment: CollectionRevealAlignment,
    ) -> bool {
        let nodes = self.collection_nodes_for_key(tree, &collection_key.into());
        let [container] = nodes.as_slice() else {
            return false;
        };
        self.reveal_collection_index_aligned(tree, *container, index, alignment)
    }

    #[must_use]
    pub fn collection_nodes_for_key(&self, tree: &UiTree, key: &Key) -> Vec<NodeId> {
        let key = crate::tree::hash_key(key.clone());
        self.collections
            .values()
            .map(|mount| mount.container)
            .filter(|container| {
                tree.get(*container)
                    .is_some_and(|record| record.key == Some(key))
            })
            .collect()
    }

    pub fn collection_item_target_aligned(
        &self,
        tree: &UiTree,
        collection_key: impl Into<Key>,
        index: usize,
        alignment: CollectionRevealAlignment,
    ) -> Option<Point> {
        let nodes = self.collection_nodes_for_key(tree, &collection_key.into());
        let [container] = nodes.as_slice() else {
            return None;
        };
        self.collection_index_target_aligned(tree, *container, index, alignment)
    }

    #[must_use]
    pub fn collection_index_target_aligned(
        &self,
        tree: &UiTree,
        container: NodeId,
        index: usize,
        alignment: CollectionRevealAlignment,
    ) -> Option<Point> {
        let mount = self.collections.get(&container.raw())?;
        let body = mount.body(tree)?;
        let rect = tree.rect(body)?;
        if !rect.h.is_finite() || rect.h <= 0.0 {
            return None;
        }
        let content = tree.content_size(body)?;
        let scroll = tree.scroll_offset(body)?;
        let y = mount.state.reveal_target_at(index, alignment, scroll.y)?;
        Some(Point::new(scroll.x, y.min((content.h - rect.h).max(0.0))))
    }

    pub fn reveal_collection_index(
        &mut self,
        tree: &mut UiTree,
        container: NodeId,
        index: usize,
    ) -> bool {
        self.reveal_collection_index_aligned(
            tree,
            container,
            index,
            CollectionRevealAlignment::Nearest,
        )
    }

    pub fn reveal_collection_index_aligned(
        &mut self,
        tree: &mut UiTree,
        container: NodeId,
        index: usize,
        alignment: CollectionRevealAlignment,
    ) -> bool {
        let Some(mount) = self.collections.get_mut(&container.raw()) else {
            return false;
        };
        let Some(body) = mount.body(tree) else {
            return false;
        };
        mount.ingest_scroll(tree);
        if !tree
            .rect(body)
            .is_some_and(|rect| rect.h.is_finite() && rect.h > 0.0)
            || tree.content_size(body).is_none()
            || !mount.state.reveal_index_aligned(index, alignment)
        {
            return false;
        }
        mount.realized = None;
        let y = mount.state.scroll().1;
        mount.write_scroll(tree, body, y);
        true
    }

    pub fn compute_layout(
        &mut self,
        tree: &mut UiTree,
        viewport: Size,
        measurer: &dyn TextMeasurer,
    ) -> Result<(), String> {
        self.compute_layout_with_row_sources(tree, viewport, measurer, &mut |sources| {
            if sources.is_empty() {
                Ok(())
            } else {
                Err("collection row sources require a registry".into())
            }
        })
    }

    pub fn compute_layout_with_row_sources(
        &mut self,
        tree: &mut UiTree,
        viewport: Size,
        measurer: &dyn TextMeasurer,
        register: &mut dyn FnMut(CollectionRowSources) -> Result<(), String>,
    ) -> Result<(), String> {
        self.compute_layout_with_row_registration(tree, viewport, measurer, &mut |registration| {
            if !registration.batches.is_empty() {
                return Err("collection row batches require a batch registry".into());
            }
            register(registration.sources)
        })
    }

    pub fn compute_layout_with_row_registration(
        &mut self,
        tree: &mut UiTree,
        viewport: Size,
        measurer: &dyn TextMeasurer,
        register: &mut dyn FnMut(CollectionRowRegistration) -> Result<(), String>,
    ) -> Result<(), String> {
        tree.layout_regions(viewport, measurer)?;
        self.probe_widths(tree, measurer)?;
        for mount in self.collections.values_mut() {
            mount.state.withhold_reports();
            mount.ingest_scroll(tree);
        }
        let settled = self.settle_collections(tree, viewport, measurer, register);
        for mount in self.collections.values_mut() {
            mount.state.publish();
        }
        settled
    }

    fn settle_collections(
        &mut self,
        tree: &mut UiTree,
        viewport: Size,
        measurer: &dyn TextMeasurer,
        register: Register<'_>,
    ) -> Result<(), String> {
        self.unbind_departed(tree);
        for mount in self.collections.values_mut() {
            mount.forget_departed(tree);
        }
        let resized = self.layout_viewport.replace(viewport) != Some(viewport);
        if self
            .collections
            .values()
            .any(|mount| mount.requires_geometry(resized))
        {
            tree.compute_layout(viewport, measurer)?;
            aqua_core::checkpoint::reach();
        }
        let mut learned = Learned::default();
        loop {
            for raw in self.collection_order() {
                let Some(mut mount) = self.collections.remove(&raw) else {
                    continue;
                };
                if tree.get(mount.container).is_none() {
                    self.prune_dead(tree);
                    continue;
                }
                let realized =
                    self.realize(&mut mount, tree, viewport, measurer, register, &mut learned);
                mount.count_reads(tree);
                self.collections.insert(raw, mount);
                if realized? {
                    self.reopen_enclosing_rows(tree, raw, &mut learned);
                }
            }
            tree.compute_layout(viewport, measurer)?;
            aqua_core::checkpoint::reach();
            let mut again = false;
            for mount in self.collections.values_mut() {
                again |= mount
                    .absorb(tree, &mut learned)
                    .map_err(|error| error.to_string())?;
            }
            if again {
                continue;
            }
            for mount in self.collections.values_mut() {
                again |= mount
                    .rest(tree, &mut learned)
                    .map_err(|error| error.to_string())?;
            }
            if !again {
                return Ok(());
            }
        }
    }

    fn collection_order(&self) -> Vec<RawId> {
        let mut order: Vec<RawId> = self.collections.keys().copied().collect();
        order.sort_unstable_by_key(|raw| (raw.index, raw.generation));
        order
    }

    fn probe_widths(&mut self, tree: &UiTree, measurer: &dyn TextMeasurer) -> Result<(), String> {
        for mount in self.collections.values_mut() {
            let width = match mount.state.descriptor().width_probe {
                None => 0.0,
                Some(index) => {
                    let row = mount
                        .state
                        .descriptor()
                        .source
                        .probe_row(index, &mount.built_plan)
                        .map_err(|error| error.to_string())?;
                    tree.count_work(|work| work.rows_built += 1);
                    let specs =
                        lower_specs_in(&row, &mount.typo).map_err(|error| error.to_string())?;
                    let [spec]: [NodeSpec; 1] = specs.try_into().map_err(|specs: Vec<_>| {
                        format!(
                            "collection width probe {index} must lower to one root, got {}",
                            specs.len()
                        )
                    })?;
                    UiTree::measure_intrinsic_width(spec, measurer, tree.layout_pixel_scale())?
                }
            };
            if !width.is_finite() || width < 0.0 {
                return Err(format!(
                    "collection width probe returned an invalid width {width}"
                ));
            }
            if mount.probe_width != width {
                mount.probe_width = width;
                mount.realized = None;
            }
        }
        Ok(())
    }

    fn reopen_enclosing_rows(&self, tree: &UiTree, inner: RawId, learned: &mut Learned) {
        if self.collections.len() < 2 {
            return;
        }
        let mut ancestors = HashSet::new();
        let mut cursor = Some(NodeId::from_raw(inner));
        while let Some(node) = cursor {
            ancestors.insert(node);
            cursor = tree.get(node).and_then(|record| record.parent);
        }
        let enclosing: HashSet<(RawId, u64)> = self
            .collections
            .iter()
            .filter(|(raw, _)| **raw != inner)
            .flat_map(|(raw, mount)| {
                let ancestors = &ancestors;
                mount
                    .rows
                    .iter()
                    .filter(move |(_, row)| ancestors.contains(&row.node))
                    .map(move |(key, _)| (*raw, *key))
            })
            .collect();
        learned
            .heights
            .retain(|(raw, key, _)| !enclosing.contains(&(*raw, *key)));
    }

    #[allow(clippy::too_many_arguments)]
    fn realize(
        &mut self,
        mount: &mut CollectionMount,
        tree: &mut UiTree,
        viewport: Size,
        measurer: &dyn TextMeasurer,
        register: Register<'_>,
        learned: &mut Learned,
    ) -> Result<bool, String> {
        let Some((body, clip)) = mount.hosts(tree) else {
            return Ok(false);
        };
        mount.pin_focus(tree, body);
        let inputs = mount.inputs(tree, body, viewport);
        learned.frame(mount.container.raw(), inputs.frame);
        if mount.realized == Some(inputs) {
            return Ok(false);
        }
        let desc = mount.state.descriptor();
        let (virtualized, width_sensitive) = (desc.virtualized, desc.source.width_sensitive());
        let width = match inputs.frame {
            Some(frame) if width_sensitive => frame.content_width,
            None if width_sensitive => 0.0,
            Some(frame) if frame.outer.w > 0.0 && frame.outer.w <= viewport.w => frame.outer.w,
            _ => viewport.w.max(0.0),
        };
        if width_sensitive && !(width.is_finite() && width > 0.0) {
            return Ok(false);
        }
        let height = visible_height(inputs.frame, viewport, mount.state.exact_total());
        mount.state.set_viewport(width, height);
        mount.adopt_plan(width);
        if let Some(frame) = inputs.frame
            && !mount.leads_from_layout
        {
            mount.leads_from_layout = true;
            mount.state.set_lead(f64::from(frame.lead));
        }
        let measurable = virtualized
            && height > 0.0
            && inputs.frame.is_some_and(|frame| frame.content_width > 0.0);
        let mut fill = Fill {
            stand: match measurable {
                true => Some(tree.open_row_stand(body)?),
                false => None,
            },
            fresh: Vec::new(),
            registration: CollectionRowRegistration::default(),
        };
        let filled = self.fill(mount, tree, viewport, inputs.frame, measurer, &mut fill);
        let closed = match fill.stand.take() {
            Some(stand) => tree.close_row_stand(stand),
            None => Ok(()),
        };
        let filled = match (filled, closed) {
            (Err(error), Err(close)) => Err(format!("{error}; {close}")),
            (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
            (Ok(runs), Ok(())) => Ok(runs),
        };
        let registered = filled.and_then(|runs| {
            let registration = fill.registration;
            if !registration.sources.is_empty() || !registration.batches.is_empty() {
                register(registration)?;
            }
            Ok(runs)
        });
        let (window, runs) = match registered {
            Ok(runs) => runs,
            Err(error) => {
                self.abandon(mount, tree, &fill.fresh);
                return Err(error);
            }
        };
        let mut moved = self.arrange(mount, tree, body, &runs)?;
        if let Some(clip) = clip {
            moved |= self.realize_header(mount, tree, clip)?;
            mount.mirror_header(tree);
        }
        mount.describe(tree);
        mount.state.set_mounted(window);
        mount.realized = Some(mount.inputs(tree, body, viewport));
        learned.realized.insert(mount.container.raw());
        Ok(moved || !fill.fresh.is_empty())
    }

    fn fill(
        &mut self,
        mount: &mut CollectionMount,
        tree: &mut UiTree,
        viewport: Size,
        frame: Option<BodyFrame>,
        measurer: &dyn TextMeasurer,
        fill: &mut Fill,
    ) -> Result<(RowRange, Vec<RowRange>), String> {
        if fill.stand.is_some() && mount.state.wants_uniform_probe() && mount.lacks(tree, 0)? {
            self.build_row(mount, tree, 0, measurer, fill)?;
        }
        let focus = mount.state.focus().unwrap_or(0);
        let (mut below, mut above) = (focus, focus);
        let window = loop {
            let height = visible_height(frame, viewport, mount.state.exact_total());
            mount.state.set_viewport_height(height);
            let window = mount.state.desired_window();
            below = below.max(window.start);
            above = above.min(window.end);
            while below < window.end && !mount.lacks(tree, below)? {
                below += 1;
            }
            while above > window.start && !mount.lacks(tree, above - 1)? {
                above -= 1;
            }
            let next = match (below < window.end, above > window.start) {
                (false, false) => break window,
                (true, false) => below,
                (false, true) => above - 1,
                (true, true) if below.abs_diff(focus) <= focus.abs_diff(above - 1) => below,
                (true, true) => above - 1,
            };
            self.build_row(mount, tree, next, measurer, fill)?;
        };
        let runs = mount.state.mounted_runs(window);
        for index in runs.iter().flat_map(|run| run.start..run.end) {
            if mount.lacks(tree, index)? {
                self.build_row(mount, tree, index, measurer, fill)?;
            }
        }
        Ok((window, runs))
    }

    fn build_row(
        &mut self,
        mount: &mut CollectionMount,
        tree: &mut UiTree,
        index: usize,
        measurer: &dyn TextMeasurer,
        fill: &mut Fill,
    ) -> Result<(), String> {
        aqua_core::checkpoint::reach();
        let key = mount.state.key_at(index).map_err(|e| e.to_string())?;
        let desc = mount.state.descriptor();
        let source = Rc::clone(&desc.source);
        let row = source
            .mount_row(index, &mount.built_plan)
            .map_err(|error| error.to_string())?;
        fill.registration.sources.extend(row.registration.sources);
        fill.registration.batches.extend(row.registration.batches);
        let one = |count: usize| format!("collection row {index} must be one element, got {count}");
        let [mut element]: [Element; 1] = splice_top_level(vec![row.element])
            .map_err(|error| error.to_string())?
            .try_into()
            .map_err(|elements: Vec<_>| one(elements.len()))?;
        let [mut spec]: [NodeSpec; 1] = lower_specs_in(&element, &mount.typo)
            .map_err(|error| error.to_string())?
            .try_into()
            .map_err(|specs: Vec<_>| one(specs.len()))?;
        let margins = vertical_row_margins(index, &spec)?;
        spec.key = Some(key);
        if desc.fixed_row_height {
            spec.style.height = fixed_extent(desc.estimated_row_height);
        }
        if desc.fixed_row_height || desc.virtualized {
            spec.style.flex_shrink = 0.0;
        }
        let previous = mount
            .rows
            .remove(&key)
            .or_else(|| mount.departing.remove(&key))
            .filter(|row| tree.get(row.node).is_some());
        if let Some(row) = &previous {
            tree.revive(row.node);
        }
        let slot = previous.as_ref().and_then(|row| row.slot);
        if slot.is_none() && index + 1 < mount.state.len() {
            spec.style.margin.bottom = Offset::Px(margins.1 + mount.state.gap());
        }
        let node = match previous.as_ref().map(|row| row.node) {
            Some(node) if tree.kind_matches(node, &spec.kind) => {
                let before = subtree_ids(tree, node);
                tree.update_spec(node, spec);
                self.retire(tree, &before);
                node
            }
            Some(node) => {
                self.release(tree, node);
                let next = tree.build_row(spec);
                if let Some(slot) = slot {
                    tree.remove(node);
                    tree.adopt_child(slot, next);
                }
                next
            }
            None => tree.build_row(spec),
        };
        mount.rows.insert(
            key,
            MountedRow {
                node,
                slot,
                revision: source.row_revision(index),
                margins,
                role: element.role_opt(),
                placed: None,
                stale: false,
                _lease: row.lease,
            },
        );
        drop(previous);
        fill.fresh.push(key);
        mount.rows_built += 1;
        tree.count_work(|work| work.rows_built += 1);
        bind_new(
            &self.scope,
            &self.sink,
            &mut self.bound,
            &mut self.collections,
            tree,
            node,
            &mut element,
            &mount.typo,
        )
        .map_err(|error| error.to_string())?;
        if let Some(stand) = &mut fill.stand
            && mount.state.wants_measure(index)
        {
            tree.drain_commands();
            let height = tree.measure_row(stand, node, measurer)?;
            mount.rows_measured += 1;
            mount
                .state
                .note_measured(index, height, margins.0, margins.1);
        }
        Ok(())
    }

    fn abandon(&mut self, mount: &mut CollectionMount, tree: &mut UiTree, fresh: &[u64]) {
        for key in fresh {
            let attached = mount.rows.get_mut(key).is_some_and(|row| {
                row.stale = true;
                tree.get(row.outer())
                    .is_some_and(|record| record.parent.is_some())
            });
            if !attached && let Some(row) = mount.rows.remove(key) {
                self.release(tree, row.outer());
                tree.remove(row.outer());
            }
        }
        mount.realized = None;
    }

    fn release(&mut self, tree: &UiTree, node: NodeId) {
        for raw in subtree_ids(tree, node) {
            self.unbind(raw);
        }
    }

    fn arrange(
        &mut self,
        mount: &mut CollectionMount,
        tree: &mut UiTree,
        body: NodeId,
        runs: &[RowRange],
    ) -> Result<bool, String> {
        let len = mount.state.len();
        let mut placed = HashSet::new();
        let mut order = Vec::new();
        let mut spacers = 0;
        let mut end = 0;
        for run in runs {
            let skipped = mount.state.exact_offset_of(run.start) - mount.state.exact_offset_of(end);
            if skipped > 0.0 {
                order.push(mount.spacer(tree, spacers, skipped));
                spacers += 1;
            }
            for index in run.start..run.end {
                let key = mount.state.key_at(index).map_err(|e| e.to_string())?;
                order.push(mount.sync_row(tree, body, key, index));
                placed.insert(key);
            }
            end = run.end;
        }
        let rest = mount.state.exact_total() - mount.state.exact_offset_of(end);
        if end < len && rest > 0.0 {
            order.push(mount.spacer(tree, spacers, rest));
            spacers += 1;
        }
        mount.spacers.truncate(spacers);
        order.extend(mount.width_probe(tree));
        let leaving: HashSet<NodeId> = mount
            .departing
            .iter()
            .filter(|(key, _)| mount.state.index_of(**key).is_none())
            .map(|(_, row)| row.outer())
            .collect();
        let (placed, unmounted): (HashMap<_, _>, HashMap<_, _>) = std::mem::take(&mut mount.rows)
            .into_iter()
            .partition(|(key, _)| placed.contains(key));
        mount.rows = placed;
        let mut before = Vec::new();
        for row in unmounted.values().chain(mount.departing.values()) {
            let outer = row.outer();
            if !tree.is_exiting(outer) {
                before.extend(subtree_ids(tree, outer));
            }
            if tree
                .get(outer)
                .is_some_and(|record| record.parent.is_none())
            {
                tree.remove(outer);
            }
        }
        let moved = tree.arrange_children(body, order, &leaving);
        self.retire(tree, &before);
        mount.forget_departed(tree);
        Ok(moved)
    }

    fn realize_header(
        &mut self,
        mount: &mut CollectionMount,
        tree: &mut UiTree,
        clip: NodeId,
    ) -> Result<bool, String> {
        if mount.header.is_some() {
            return Ok(false);
        }
        let source = Rc::clone(&mount.state.descriptor().source);
        let Some(mut element) = source.header(&mount.built_plan) else {
            return Ok(false);
        };
        let specs = lower_specs_in(&element, &mount.typo).map_err(|error| error.to_string())?;
        let before = subtree_ids(tree, clip);
        let nodes = tree.sync_children(clip, specs);
        self.retire(tree, &before);
        if let [bar] = nodes.as_slice() {
            bind_new(
                &self.scope,
                &self.sink,
                &mut self.bound,
                &mut self.collections,
                tree,
                *bar,
                &mut element,
                &mount.typo,
            )
            .map_err(|error| error.to_string())?;
        }
        mount.header = Some(RetainedHeader {
            role: element.role_opt(),
            nodes,
        });
        Ok(true)
    }
}

pub(super) fn bind_collection(
    collections: &mut HashMap<RawId, CollectionMount>,
    tree: &mut UiTree,
    id: NodeId,
    el: &mut Element,
    inherited: &TypoChain,
) -> Result<(), MountError> {
    let Some(desc) = el.collection_descriptor().cloned() else {
        return Ok(());
    };
    let typo = inherited.child(&el.typo_chain());
    if let Some(mount) = collections.get_mut(&id.raw()) {
        if mount.typo == typo && same_snapshot(&mount.state, &desc) {
            return Ok(());
        }
        mount.state.withhold_reports();
        mount.ingest_scroll(tree);
        let adopted = mount.adopt(tree, desc, typo);
        mount.count_reads(tree);
        return adopted.map_err(MountError::Lower);
    }
    let state = CollectionState::new(desc).map_err(LowerError::Collection)?;
    let mut mount = CollectionMount {
        container: id,
        built_plan: state.plan().clone(),
        state,
        typo,
        header: None,
        rows: HashMap::new(),
        departing: HashMap::new(),
        spacers: Vec::new(),
        probe: None,
        probe_width: 0.0,
        pin: None,
        last_tree_scroll: Point::ZERO,
        leads_from_layout: false,
        realized: None,
        rows_built: 0,
        rows_measured: 0,
        counted: SourceReads::default(),
    };
    mount.count_reads(tree);
    if let Some((body, _)) = mount.hosts(tree)
        && mount.state.descriptor().virtualized
    {
        let reserve = mount.spacer(tree, 0, mount.state.exact_total());
        tree.arrange_children(body, vec![reserve], &HashSet::new());
    }
    collections.insert(id.raw(), mount);
    Ok(())
}
