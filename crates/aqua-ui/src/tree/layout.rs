use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use aqua_core::hash::FastMap;
use aqua_core::{NodeId, Point, RawId, Rect, Size};
use taffy::{AvailableSpace, TaffyTree};

use super::text::leaf_measure;
use super::{LeafCtx, NodeKind, NodeSpec, UiTree};
use crate::incremental::{FullLayout, LayoutWork};
use crate::layout::TextMeasurer;
use crate::region::Regions;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BodyFrame {
    pub outer: Rect,
    pub content_width: f32,
    pub lead: f32,
}

pub(crate) struct RowStand {
    node: taffy::NodeId,
    available: taffy::geometry::Size<AvailableSpace>,
    unseated: HashSet<NodeId>,
}

/// Per-frame dirty statistics. Proves that a local update costs work
/// proportional to its dependency closure, not to total tree size:
/// paint-only updates skip Taffy entirely (`layout_skipped`), and hosts can
/// gate scene re-emission on [`FrameStats::content_version`].
#[derive(Debug, Clone, Default)]
pub struct FrameStats {
    /// Whether Taffy was skipped (viewport and layout version unchanged).
    pub layout_skipped: bool,
    /// Commands drained at the start of the last `compute_layout`.
    pub commands_drained: usize,
    /// Taffy leaf-measure calls during the last `compute_layout`.
    pub nodes_measured: usize,
    /// Rects committed during the last `compute_layout`.
    pub nodes_traversed: usize,
    /// Nodes the last `compute_layout` looked at, dirty scan plus commit.
    pub nodes_visited: usize,
    /// Scene ops produced by the last [`UiTree::emit_scene`].
    pub scene_ops: usize,
    /// [`UiTree::content_version`] at the last emit.
    pub content_version: u64,
}

pub(super) struct LayoutState {
    pub(super) taffy: TaffyTree<LeafCtx>,
    pub(super) tmap: FastMap<RawId, taffy::NodeId>,
    pub(super) content: HashMap<RawId, Size>,
    pub(super) pixel_scale: Option<f32>,
    styles_dirty: bool,
    pub(super) full: Option<FullLayout>,
    pub(super) boundaries: HashSet<NodeId>,
    pub(super) pending_boundaries: HashSet<NodeId>,
    work: LayoutWork,
    pub(super) regions: Regions,
    pub(super) region_errors: Vec<String>,
    laying_regions: bool,
    pub(super) region_layouts: HashSet<NodeId>,
    pub(super) pending_region_layouts: HashSet<NodeId>,
    region_viewport: Option<Size>,
    pub(super) version: u64,
    committed_version: u64,
    pub(super) last_viewport: Option<Size>,
    pub(super) last_stats: FrameStats,
    visited: Cell<usize>,
    laid_ahead: HashSet<RawId>,
}

impl Default for LayoutState {
    fn default() -> Self {
        Self {
            taffy: TaffyTree::new(),
            tmap: Default::default(),
            content: HashMap::new(),
            pixel_scale: None,
            styles_dirty: false,
            full: Some(FullLayout::FirstLayout),
            boundaries: HashSet::new(),
            pending_boundaries: HashSet::new(),
            work: LayoutWork::default(),
            regions: HashMap::new(),
            region_errors: Vec::new(),
            laying_regions: false,
            region_layouts: HashSet::new(),
            pending_region_layouts: HashSet::new(),
            region_viewport: None,
            version: 0,
            committed_version: 0,
            last_viewport: None,
            last_stats: FrameStats::default(),
            visited: Cell::new(0),
            laid_ahead: HashSet::new(),
        }
    }
}

impl UiTree {
    pub(crate) fn measure_intrinsic_width(
        spec: NodeSpec,
        measurer: &dyn TextMeasurer,
        scale: Option<f32>,
    ) -> Result<f32, String> {
        let mut tree = Self::new();
        tree.set_layout_pixel_scale(scale);
        let root = tree.mount_spec(spec);
        let dirty = tree.collect_dirty_layout(root);
        tree.sync_layout_styles(&dirty)?;
        let troot = tree.layout.tmap[&root.raw()];
        tree.layout
            .taffy
            .compute_layout_with_measure(
                troot,
                taffy::geometry::Size {
                    width: AvailableSpace::MaxContent,
                    height: AvailableSpace::MaxContent,
                },
                leaf_measure(measurer, scale, &mut 0),
            )
            .map_err(|error| format!("taffy layout failed: {error:?}"))?;
        let width = tree
            .layout
            .taffy
            .layout(troot)
            .map_err(|error| format!("taffy layout failed: {error:?}"))?
            .size
            .width;
        Ok(width / scale.unwrap_or(1.0))
    }

    pub(crate) fn layout_pixel_scale(&self) -> Option<f32> {
        self.layout.pixel_scale
    }

    pub fn take_layout_visited(&self) -> usize {
        self.layout.visited.replace(0)
    }

    pub fn set_layout_pixel_scale(&mut self, scale: Option<f32>) -> bool {
        if scale.is_some_and(|value| !value.is_finite() || value <= 0.0) {
            return false;
        }
        if self.layout.pixel_scale == scale {
            return false;
        }
        self.layout.pixel_scale = scale;
        self.require_full_layout(FullLayout::ScaleChanged);
        self.layout.styles_dirty = true;
        if scale.is_some() {
            self.layout.taffy.disable_rounding();
        } else {
            self.layout.taffy.enable_rounding();
        }
        for &node in self.layout.tmap.values() {
            let _ = self.layout.taffy.mark_dirty(node);
        }
        self.bump_layout();
        for (_, record) in self.nodes.iter_mut() {
            record.dirty_layout = true;
            record.dirty_paint = true;
            record.paint_rev = self.dirty.content_version;
        }
        true
    }

    pub(super) fn require_full_layout(&mut self, reason: FullLayout) {
        self.layout.full.get_or_insert(reason);
    }

    pub fn invalidate_layout_cache(&mut self) {
        self.require_full_layout(FullLayout::CacheInvalidated);
        for &node in self.layout.tmap.values() {
            let _ = self.layout.taffy.mark_dirty(node);
        }
        for (_, node) in self.nodes.iter_mut() {
            node.bounds = None;
        }
        self.layout.content.clear();
        self.bump_layout();
    }

    /// Layout version: bumped by every layout-invalidating mutation.
    #[must_use]
    pub fn layout_version(&self) -> u64 {
        self.layout.version
    }

    /// Statistics for the last layout + emit.
    #[must_use]
    pub fn last_stats(&self) -> FrameStats {
        self.layout.last_stats.clone()
    }

    pub(super) fn bump_layout(&mut self) {
        self.layout.version += 1;
        self.dirty.content_version += 1;
        self.dirty.non_fill_version = self.dirty.content_version;
    }

    /// Scroll content size from the last layout.
    #[must_use]
    pub fn content_size(&self, id: NodeId) -> Option<Size> {
        self.layout.content.get(&id.raw()).copied()
    }

    #[must_use]
    pub fn padding(&self, id: NodeId) -> Option<aqua_core::Insets> {
        let record = self.get(id)?;
        record.style.padding.fixed().or_else(|| {
            let layout = self
                .layout
                .taffy
                .layout(*self.layout.tmap.get(&id.raw())?)
                .unwrap_or_else(|error| {
                    panic!("invariant: missing layout for padding on {id:?}: {error}")
                });
            let scale = self.layout.pixel_scale.unwrap_or(1.0);
            Some(aqua_core::Insets {
                left: layout.padding.left / scale,
                right: layout.padding.right / scale,
                top: layout.padding.top / scale,
                bottom: layout.padding.bottom / scale,
            })
        })
    }

    pub(crate) fn body_frame(&self, body: NodeId) -> Option<BodyFrame> {
        let outer = self.rect(body)?;
        let layout = self
            .layout
            .taffy
            .unrounded_layout(*self.layout.tmap.get(&body.raw())?);
        let scale = self.layout.pixel_scale.unwrap_or(1.0);
        let sides =
            layout.padding.left + layout.padding.right + layout.border.left + layout.border.right;
        Some(BodyFrame {
            outer,
            content_width: ((outer.w * scale - sides).round() / scale).max(0.0),
            lead: (layout.padding.top + layout.border.top) / scale,
        })
    }

    pub(crate) fn laid_out_height(&self, id: NodeId) -> Option<f32> {
        self.rect(id)?;
        let layout = self
            .layout
            .taffy
            .unrounded_layout(*self.layout.tmap.get(&id.raw())?);
        Some(layout.size.height / self.layout.pixel_scale.unwrap_or(1.0))
    }

    pub(crate) fn open_row_stand(&mut self, body: NodeId) -> Result<RowStand, String> {
        let container = *self
            .layout
            .tmap
            .get(&body.raw())
            .ok_or_else(|| format!("collection body {body:?} has no layout node"))?;
        let size = self.layout.taffy.unrounded_layout(container).size;
        let mut style = self
            .layout
            .taffy
            .style(container)
            .map_err(|error| format!("collection body {body:?} has no style: {error:?}"))?
            .clone();
        style.position = taffy::style::Position::Relative;
        style.size = taffy::geometry::Size {
            width: taffy::style::Dimension::length(size.width),
            height: taffy::style::Dimension::length(size.height),
        };
        style.min_size = taffy::geometry::Size {
            width: taffy::style::LengthPercentageAuto::auto(),
            height: taffy::style::LengthPercentageAuto::auto(),
        };
        style.max_size = style.min_size;
        style.margin = taffy::geometry::Rect {
            left: taffy::style::LengthPercentageAuto::length(0.0),
            right: taffy::style::LengthPercentageAuto::length(0.0),
            top: taffy::style::LengthPercentageAuto::length(0.0),
            bottom: taffy::style::LengthPercentageAuto::length(0.0),
        };
        let node = self
            .layout
            .taffy
            .new_leaf_with_context(style, LeafCtx { text: None })
            .map_err(|error| format!("collection body {body:?} has no row stand: {error:?}"))?;
        Ok(RowStand {
            node,
            available: taffy::geometry::Size {
                width: AvailableSpace::Definite(size.width),
                height: AvailableSpace::Definite(size.height),
            },
            unseated: HashSet::new(),
        })
    }

    pub(crate) fn measure_row(
        &mut self,
        stand: &mut RowStand,
        row: NodeId,
        measurer: &dyn TextMeasurer,
    ) -> Result<f32, String> {
        let node = *self
            .layout
            .tmap
            .get(&row.raw())
            .ok_or_else(|| format!("collection row {row:?} has no layout node"))?;
        let dirty = self.collect_dirty_layout(row);
        self.sync_styles_of(&dirty, self.layout.styles_dirty)?;
        self.layout.laid_ahead.extend(dirty);
        stand
            .unseated
            .extend(self.get(row).and_then(|record| record.parent));
        let failed = |error| format!("collection row {row:?} failed to lay out: {error:?}");
        self.layout
            .taffy
            .set_children(stand.node, &[node])
            .map_err(failed)?;
        let mut measured = 0;
        let scale = self.layout.pixel_scale;
        self.layout
            .taffy
            .compute_layout_with_measure(
                stand.node,
                stand.available,
                leaf_measure(measurer, scale, &mut measured),
            )
            .map_err(failed)?;
        self.layout.work.measured += measured;
        Ok(self.layout.taffy.unrounded_layout(node).size.height / scale.unwrap_or(1.0))
    }

    pub(crate) fn close_row_stand(&mut self, stand: RowStand) -> Result<(), String> {
        let failed = |error| format!("collection row stand failed to close: {error:?}");
        self.layout
            .taffy
            .set_children(stand.node, &[])
            .map_err(failed)?;
        self.layout.taffy.remove(stand.node).map_err(failed)?;
        for parent in stand.unseated {
            if let Some(record) = self.get(parent) {
                let children = record.children.clone();
                self.seat_in_taffy(parent, &children);
                self.mark_layout_dirty(parent);
            }
        }
        Ok(())
    }

    pub fn mark_layout_dirty(&mut self, mut id: NodeId) {
        let changed = id;
        self.note_paint_change(id);
        self.bump_layout();
        loop {
            if self.layout.region_layouts.contains(&id) {
                self.layout.pending_region_layouts.insert(id);
            }
            self.trace_work(id, crate::program::WorkStage::LayoutInvalidated);
            let Some(rec) = self.nodes.get_mut(id.raw()) else {
                return;
            };
            rec.dirty_layout = true;
            if let Some(&node) = self.layout.tmap.get(&id.raw()) {
                let _ = self.layout.taffy.mark_dirty(node);
            }
            let fixed = |extent| matches!(extent, crate::style::Extent::Length(crate::style::Length::Px(px)) if px.is_finite() && px >= 0.0);
            let contained = id != changed
                && rec.style.absolute.is_some()
                && fixed(rec.style.width)
                && fixed(rec.style.height)
                && matches!(rec.kind, NodeKind::Box(_))
                && rec.parent.is_some()
                && self.layout.pixel_scale.is_none()
                && self.topology.hoist_guards.is_empty();
            if rec.bounds.is_some() && (contained || self.layout.boundaries.contains(&id)) {
                self.layout.pending_boundaries.insert(id);
                if contained && !self.layout.region_layouts.is_empty() {
                    self.invalidate_region_layout(id);
                }
                return;
            }
            match rec.parent {
                Some(parent) => id = parent,
                None => {
                    if self.root == Some(id) || self.topology.portal_roots.contains(&id) {
                        self.require_full_layout(FullLayout::ChangeReachedRoot);
                    }
                    return;
                }
            }
        }
    }

    pub fn set_layout_boundary(&mut self, id: NodeId, size: Size) -> bool {
        if !size.w.is_finite() || !size.h.is_finite() || size.w < 0.0 || size.h < 0.0 {
            return false;
        }
        let Some(record) = self.get(id) else {
            return false;
        };
        let mut style = record.style.clone();
        style.width = crate::style::Extent::Length(crate::style::Length::Px(size.w));
        style.min_width = crate::style::Length::Px(size.w);
        style.max_width = crate::style::Length::Px(size.w);
        style.height = crate::style::Extent::Length(crate::style::Length::Px(size.h));
        style.min_height = crate::style::Length::Px(size.h);
        style.max_height = crate::style::Length::Px(size.h);
        style.flex_grow = 0.0;
        style.flex_shrink = 0.0;
        self.set_style(id, style);
        self.layout.boundaries.insert(id);
        if let Some(mut paint) = self.paint(id)
            && paint.opacity.is_none()
        {
            paint.opacity = Some(1.0);
            self.set_paint(id, paint);
        }
        self.require_full_layout(FullLayout::BoundaryResized);
        true
    }

    fn collect_dirty_layout(&self, root: NodeId) -> HashSet<RawId> {
        let mut dirty = HashSet::new();
        let mut visited = 0usize;
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            visited += 1;
            let Some(&t) = self.layout.tmap.get(&id.raw()) else {
                continue;
            };
            if !self.layout.taffy.dirty(t).unwrap_or(true) {
                continue;
            }
            dirty.insert(id.raw());
            if let Some(rec) = self.nodes.get(id.raw()) {
                stack.extend(rec.children.iter().copied());
            }
        }
        self.layout.visited.set(self.layout.visited.get() + visited);
        dirty
    }

    fn sync_layout_styles(&mut self, dirty: &HashSet<RawId>) -> Result<(), String> {
        if self.layout.pixel_scale.is_none() && !self.layout.styles_dirty {
            return Ok(());
        }
        self.sync_styles_of(dirty, self.layout.styles_dirty)?;
        self.layout.styles_dirty = false;
        Ok(())
    }

    fn sync_styles_of(&mut self, dirty: &HashSet<RawId>, full: bool) -> Result<(), String> {
        if self.layout.pixel_scale.is_none() && !full {
            return Ok(());
        }
        for &id in dirty {
            let Some(record) = self.nodes.get(id) else {
                continue;
            };
            if !full && !record.dirty_layout {
                continue;
            }
            let Some(&node) = self.layout.tmap.get(&id) else {
                continue;
            };
            let style = match self.layout.pixel_scale {
                Some(scale) => {
                    let mut style = crate::layout::editor::to_taffy(&record.style, scale);
                    let paint = match &record.kind {
                        NodeKind::Box(content) => content.paint_ref(),
                        _ => std::borrow::Cow::Borrowed(record.paint()),
                    };
                    let widths = paint.hsla_border.map(|border| border.widths).or_else(|| {
                        paint.border.map(|border| {
                            paint
                                .border_widths
                                .unwrap_or_else(|| aqua_core::Insets::uniform(border.width))
                        })
                    });
                    if let Some(widths) = widths {
                        style.border = crate::layout::editor::border_to_taffy(widths, scale);
                    }
                    style
                }
                None => crate::style::to_taffy(&record.style),
            };
            if self
                .layout
                .taffy
                .style(node)
                .map_err(|error| format!("taffy style failed: {error:?}"))?
                != &style
            {
                self.layout
                    .taffy
                    .set_style(node, style)
                    .map_err(|error| format!("taffy set_style failed: {error:?}"))?;
            }
        }
        Ok(())
    }

    fn commit_layout(
        &mut self,
        root: NodeId,
        dirty: &HashSet<RawId>,
        scale: Option<f32>,
        device_scale: f32,
        origin: Point,
    ) -> (usize, usize) {
        if self.root == Some(root) {
            self.scene.last_hit.take();
        }
        let mut committed = 0usize;
        let mut visited = 0usize;
        let mut stack = vec![(root, origin.x, origin.y)];
        while let Some((id, ox, oy)) = stack.pop() {
            visited += 1;
            let Some(&t) = self.layout.tmap.get(&id.raw()) else {
                continue;
            };
            let Ok(layout) = self.layout.taffy.layout(t) else {
                continue;
            };
            let x = ox + layout.location.x;
            let y = oy + layout.location.y;
            let rect = match scale {
                Some(scale) => crate::layout::editor::snap_absolute_bounds(
                    Point::new(x, y),
                    Size::new(layout.size.width, layout.size.height),
                    scale,
                ),
                None => Rect::from_origin_size(
                    Point::new(x, y),
                    Size::new(layout.size.width, layout.size.height),
                ),
            };
            let Some(record) = self.nodes.get_mut(id.raw()) else {
                continue;
            };
            let previous = record.bounds.replace(rect);
            let moved = previous != Some(rect);
            if moved {
                if let Some(hit) = self.scene.last_hit.get()
                    && (rect.contains(hit.at)
                        || previous.is_some_and(|old| old.contains(hit.at))
                        || hit.target == Some(id))
                {
                    self.scene.last_hit.take();
                }
                self.note_paint_change(id);
            }
            let was_dirty = dirty.contains(&id.raw());
            if !moved && !was_dirty {
                continue;
            }
            committed += 1;
            self.trace_work(id, crate::program::WorkStage::LayoutCommitted);
            let anchor_shift =
                previous.and_then(|old| self.scroll_anchor_shift(id, old, device_scale));
            let Some(rec) = self.nodes.get_mut(id.raw()) else {
                continue;
            };
            rec.dirty_layout = false;
            rec.dirty_paint = false;
            let is_scroll = matches!(rec.kind, NodeKind::Scroll(_));
            let children = rec.children.clone();
            if is_scroll {
                let mut extent = Size::ZERO;
                for c in &children {
                    if let Some(&ct) = self.layout.tmap.get(&c.raw())
                        && let Ok(cl) = self.layout.taffy.layout(ct)
                    {
                        extent.w = extent.w.max(cl.location.x + cl.size.width);
                        extent.h = extent.h.max(cl.location.y + cl.size.height);
                    }
                }
                let extent = Size::new(extent.w / device_scale, extent.h / device_scale);
                self.layout.content.insert(id.raw(), extent);
                if let NodeKind::Scroll(scroll) = &mut rec.kind {
                    if let Some(shift) = anchor_shift {
                        scroll.offset =
                            Point::new(scroll.offset.x + shift.x, scroll.offset.y + shift.y);
                    }
                    scroll.offset.x = scroll.offset.x.clamp(0.0, (extent.w - rect.w).max(0.0));
                    scroll.offset.y = scroll.offset.y.clamp(0.0, (extent.h - rect.h).max(0.0));
                }
            }
            for c in children.into_iter().rev() {
                stack.push((c, x, y));
            }
        }
        (committed, visited)
    }

    fn scroll_anchor(&self, scroll: NodeId, view: Rect) -> Option<NodeId> {
        let overlaps = |bounds: Rect| {
            bounds.bottom() > view.y
                && bounds.y < view.bottom()
                && bounds.right() > view.x
                && bounds.x < view.right()
        };
        let mut candidates = self.nodes.get(scroll.raw())?.children.as_slice();
        let mut anchor = None;
        while let Some((node, record, bounds)) = candidates.iter().find_map(|child| {
            let record = self.nodes.get(child.raw())?;
            record
                .bounds
                .filter(|bounds| overlaps(*bounds))
                .map(|bounds| (*child, record, bounds))
        }) {
            anchor = Some(node);
            if bounds.y >= view.y
                || record.children.is_empty()
                || matches!(record.kind, NodeKind::Scroll(_))
            {
                break;
            }
            candidates = record.children.as_slice();
        }
        anchor
    }

    fn scroll_anchor_shift(&self, scroll: NodeId, old: Rect, device_scale: f32) -> Option<Point> {
        let record = self.nodes.get(scroll.raw())?;
        let NodeKind::Scroll(content) = &record.kind else {
            return None;
        };
        let in_collection = |node: Option<NodeId>| {
            node.and_then(|node| self.nodes.get(node.raw()))
                .is_some_and(|record| record.semantics.collection.is_some())
        };
        if content.offset == Point::ZERO
            || in_collection(Some(scroll))
            || in_collection(record.parent)
        {
            return None;
        }
        let view = Rect::from_origin_size(
            Point::new(old.x + content.offset.x, old.y + content.offset.y),
            old.size(),
        );
        let anchor = self.scroll_anchor(scroll, view)?;
        let before = self.nodes.get(anchor.raw())?.bounds?;
        let mut placed = Point::ZERO;
        let mut current = anchor;
        while current != scroll {
            let layout = self
                .layout
                .taffy
                .layout(*self.layout.tmap.get(&current.raw())?)
                .ok()?;
            placed = Point::new(placed.x + layout.location.x, placed.y + layout.location.y);
            current = self.nodes.get(current.raw())?.parent?;
        }
        let shift = Point::new(
            placed.x / device_scale - (before.x - old.x),
            placed.y / device_scale - (before.y - old.y),
        );
        let pixel = 1.0 / device_scale;
        (shift.x.abs() >= pixel || shift.y.abs() >= pixel).then_some(shift)
    }

    pub fn compute_layout(
        &mut self,
        viewport: Size,
        measurer: &dyn TextMeasurer,
    ) -> Result<(), String> {
        self.text.shaping_profile = measurer.shaping_profile();
        let drained = self.commands.sink.len();
        self.drain_commands();
        if self.layout.last_viewport == Some(viewport)
            && self.layout.version == self.layout.committed_version
            && self.root.is_some()
        {
            self.layout.last_stats = FrameStats {
                layout_skipped: true,
                commands_drained: drained,
                nodes_measured: 0,
                nodes_traversed: 0,
                nodes_visited: 0,
                scene_ops: self.layout.last_stats.scene_ops,
                content_version: self.dirty.content_version,
            };
            return Ok(());
        }
        let Some(root) = self.root else {
            return Ok(());
        };
        let Some(&troot) = self.layout.tmap.get(&root.raw()) else {
            return Err("root has no taffy node".into());
        };
        if self.layout.full.is_none()
            && !self.layout.styles_dirty
            && self.layout.last_viewport == Some(viewport)
            && !self.layout.pending_boundaries.is_empty()
        {
            self.compute_boundary_layouts(viewport, measurer)?;
            return Ok(());
        }
        let visited_before = self.layout.visited.get();
        let drained = self.commands.sink.len();
        self.drain_commands();
        let mut dirty = self.collect_dirty_layout(root);
        self.sync_layout_styles(&dirty)?;
        dirty.extend(self.layout.laid_ahead.drain());
        self.release_replaced_hoist_guards();
        let mut nodes_measured = 0;
        let scale = self.layout.pixel_scale;
        let device_scale = scale.unwrap_or(1.0);
        self.layout
            .taffy
            .compute_layout_with_measure(
                troot,
                taffy::geometry::Size {
                    width: AvailableSpace::Definite(viewport.w * device_scale),
                    height: AvailableSpace::Definite(viewport.h * device_scale),
                },
                leaf_measure(measurer, scale, &mut nodes_measured),
            )
            .map_err(|e| format!("taffy layout failed: {e:?}"))?;
        self.release_hoist_guards();
        let (committed, commit_visited) =
            self.commit_layout(root, &dirty, scale, device_scale, Point::ZERO);
        self.layout
            .visited
            .set(self.layout.visited.get() + commit_visited);
        self.layout.committed_version = self.layout.version;
        self.layout.pending_boundaries.clear();
        let resized = self.layout.last_viewport.replace(viewport) != Some(viewport);
        let reason = self.layout.full.take().unwrap_or(match resized {
            true => FullLayout::ViewportChanged,
            false => FullLayout::ChangeOutsideRoot,
        });
        self.count_work(|work| {
            work.full_layout.get_or_insert(reason);
        });
        self.layout.work.passes += 1;
        self.layout.work.measured += nodes_measured;
        self.layout.work.committed += committed;
        self.layout.last_stats = FrameStats {
            layout_skipped: false,
            commands_drained: drained,
            nodes_measured,
            nodes_traversed: committed,
            nodes_visited: self.layout.visited.get() - visited_before,
            scene_ops: self.layout.last_stats.scene_ops,
            content_version: self.dirty.content_version,
        };
        Ok(())
    }

    fn compute_boundary_layouts(
        &mut self,
        viewport: Size,
        measurer: &dyn TextMeasurer,
    ) -> Result<(), String> {
        self.release_replaced_hoist_guards();
        let mut roots: Vec<_> = self.layout.pending_boundaries.iter().copied().collect();
        roots.sort_unstable_by_key(|node| (node.raw().index, node.raw().generation));
        let mut measured = 0;
        let mut committed = 0;
        let before = self.layout.visited.get();
        let scale = self.layout.pixel_scale;
        let device_scale = scale.unwrap_or(1.0);
        let roots_count = roots.len();
        for root in roots {
            let node = self.layout.tmap[&root.raw()];
            let rect = self
                .rect(root)
                .expect("layout boundaries have committed bounds");
            let position = self
                .layout
                .taffy
                .layout(node)
                .map_err(|error| error.to_string())?
                .location;
            let origin = Point::new(
                rect.x * device_scale - position.x,
                rect.y * device_scale - position.y,
            );
            let mut dirty = self.collect_dirty_layout(root);
            self.sync_layout_styles(&dirty)?;
            dirty.extend(self.layout.laid_ahead.iter().copied());
            self.layout
                .taffy
                .compute_contained_layout_with_measure(
                    node,
                    leaf_measure(measurer, scale, &mut measured),
                )
                .map_err(|error| error.to_string())?;
            let (count, visited) = self.commit_layout(root, &dirty, scale, device_scale, origin);
            committed += count;
            self.layout.visited.set(self.layout.visited.get() + visited);
        }
        self.layout.work.passes += roots_count;
        self.layout.work.measured += measured;
        self.layout.work.committed += committed;
        self.layout.pending_boundaries.clear();
        self.layout.laid_ahead.clear();
        self.layout.committed_version = self.layout.version;
        self.layout.last_viewport = Some(viewport);
        self.layout.last_stats = FrameStats {
            layout_skipped: false,
            commands_drained: 0,
            nodes_measured: measured,
            nodes_traversed: committed,
            nodes_visited: self.layout.visited.get() - before,
            scene_ops: self.layout.last_stats.scene_ops,
            content_version: self.dirty.content_version,
        };
        Ok(())
    }

    pub fn dispose_regions(&mut self) {
        self.layout.regions.clear();
        self.layout.region_layouts.clear();
        self.layout.pending_region_layouts.clear();
    }

    pub fn layout_work(&self) -> crate::incremental::LayoutWork {
        self.layout.work
    }

    pub fn install_region(
        &mut self,
        node: NodeId,
        mut region: Box<dyn crate::region::MountedRegion>,
    ) {
        if self.layout.regions.remove(&node).is_some() {
            let children = self.content_children(node);
            self.remove_children_batch(node, &children);
        }
        if let Err(error) = region.update(self) {
            self.layout.region_errors.push(error);
        }
        if region.needs_layout() {
            self.layout.region_layouts.insert(node);
            self.layout.pending_region_layouts.insert(node);
        }
        self.layout.regions.insert(node, region);
    }

    pub(super) fn invalidate_region_layout(&mut self, node: NodeId) {
        let mut cursor = Some(node);
        while let Some(id) = cursor {
            if self.layout.region_layouts.contains(&id) {
                self.layout.pending_region_layouts.insert(id);
            }
            cursor = self.get(id).and_then(|record| record.parent);
        }
    }

    pub fn layout_regions(
        &mut self,
        viewport: Size,
        measurer: &dyn TextMeasurer,
    ) -> Result<(), String> {
        if self.layout.laying_regions {
            return Ok(());
        }
        self.drain_commands();
        if let Some(error) = self.layout.region_errors.pop() {
            return Err(error);
        }
        if self.layout.region_viewport != Some(viewport) {
            self.layout
                .pending_region_layouts
                .extend(self.layout.region_layouts.iter().copied());
            self.layout.region_viewport = Some(viewport);
        }
        self.layout.laying_regions = true;
        let mut processed = HashSet::new();
        let result = (|| {
            loop {
                let mut nodes: Vec<_> = std::mem::take(&mut self.layout.pending_region_layouts)
                    .into_iter()
                    .filter(|node| !processed.contains(node))
                    .collect();
                if nodes.is_empty() {
                    break;
                }
                nodes.sort_unstable_by_key(|node| (node.raw().index, node.raw().generation));
                for node in nodes {
                    processed.insert(node);
                    if let Some(mut region) = self.layout.regions.remove(&node) {
                        self.layout.work.regions += 1;
                        let result = region.layout(self, viewport, measurer);
                        if self.get(node).is_some() {
                            self.layout.regions.insert(node, region);
                        }
                        result?;
                    }
                }
            }
            Ok(())
        })();
        self.layout.laying_regions = false;
        result
    }
}
