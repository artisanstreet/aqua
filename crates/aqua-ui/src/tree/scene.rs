use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use aqua_core::{
    media_layer, DisplayItem, NodeId, Oklch, Point, RawId, Rect, Size, TextRun, Transform2D,
};

use super::canvas::CanvasPainter;
use super::{CanvasPaintContext, MotionPresentation, NodeKind, NodeRecord, UiTree};
use crate::incremental::{CachedEmissionContext, FullEmission, SceneFragments};
use crate::style::Paint;

#[derive(Clone, Copy, Debug)]
pub(super) struct ScrollSlot {
    view: Rect,
    window: Rect,
    op: u32,
    volatile: bool,
    generation: u64,
}

const SCROLL_OVERSCAN_MIN: f32 = 160.0;

const SCROLL_OVERSCAN_MAX: f32 = 480.0;

fn encoded_clip(
    rect: Rect,
    corners: aqua_core::CornerRadii,
    paint: &Paint,
    scale: Option<f32>,
) -> DisplayItem {
    let widths = paint
        .hsla_border
        .filter(|border| border.color.a > 0.0)
        .map(|border| border.widths)
        .or_else(|| {
            paint
                .border
                .filter(|border| border.color.alpha > 0.0)
                .map(|border| {
                    paint
                        .border_widths
                        .unwrap_or_else(|| aqua_core::Insets::uniform(border.width))
                })
        })
        .map(|widths| match scale {
            Some(scale) => {
                let stroke = |width| aqua_core::geometry::snap_device_stroke(width, scale) / scale;
                aqua_core::Insets {
                    top: stroke(widths.top),
                    right: stroke(widths.right),
                    bottom: stroke(widths.bottom),
                    left: stroke(widths.left),
                }
            }
            None => widths,
        })
        .unwrap_or_else(|| aqua_core::Insets::uniform(0.0));
    let bounds = rect.inset(widths);
    let inner = |radius: f32, a: f32, b: f32| (radius - a.min(b)).max(0.0);
    let corners = aqua_core::CornerRadii {
        top_left: inner(corners.top_left, widths.top, widths.left),
        top_right: inner(corners.top_right, widths.top, widths.right),
        bottom_right: inner(corners.bottom_right, widths.bottom, widths.right),
        bottom_left: inner(corners.bottom_left, widths.bottom, widths.left),
    };
    if corners == aqua_core::CornerRadii::default() {
        DisplayItem::PushContentMask { bounds }
    } else {
        DisplayItem::PushRoundedClip { bounds, corners }
    }
}

fn rect_contains_rect(outer: Rect, inner: Rect) -> bool {
    outer.x <= inner.x
        && outer.y <= inner.y
        && outer.right() >= inner.right()
        && outer.bottom() >= inner.bottom()
}

#[derive(Clone, Copy)]
pub(crate) struct VisualSpace<'a> {
    offset: Point,
    world: Transform2D,
    presentation: Option<&'a MotionPresentation>,
}

impl<'a> VisualSpace<'a> {
    pub(crate) const ROOT: Self = Self {
        offset: Point::ZERO,
        world: Transform2D::IDENTITY,
        presentation: None,
    };

    pub(crate) fn presented(tree: &'a UiTree) -> Self {
        Self {
            presentation: (!tree.timeline.presentation.is_empty())
                .then_some(&tree.timeline.presentation),
            ..Self::ROOT
        }
    }

    pub(crate) fn enter(
        &mut self,
        id: NodeId,
        record: &NodeRecord,
        bounds: Rect,
    ) -> (Transform2D, bool) {
        if let Some(layer) = self.presentation.and_then(|p| p.layers.get(&id)) {
            self.world = Transform2D::translate(layer.x, layer.y).then(self.world);
        }
        let rect = bounds.translate(self.offset.x, self.offset.y);
        let (transform, clips) = match &record.kind {
            NodeKind::Box(content) => match &content.paint {
                crate::style::PaintValue::Styled(paint) => (paint.transform, paint.clip),
                _ => (None, false),
            },
            NodeKind::Scroll(scroll) => {
                let shift = self
                    .presentation
                    .and_then(|p| p.content_shifts.get(&id))
                    .copied()
                    .unwrap_or(Point::ZERO);
                self.offset.x -= scroll.offset.x - shift.x;
                self.offset.y -= scroll.offset.y - shift.y;
                (record.paint().transform, true)
            }
            _ => (record.paint().transform, false),
        };
        let presented = self.presentation.and_then(|p| p.translations.get(&id));
        let anchored = transform.map(|transform| {
            Transform2D::translate(-rect.x, -rect.y)
                .then(transform)
                .then(Transform2D::translate(rect.x, rect.y))
        });
        let anchored = match (anchored, presented) {
            (anchored, Some(at)) => Some(Transform2D {
                tx: at.x,
                ty: at.y,
                ..anchored.unwrap_or(Transform2D::IDENTITY)
            }),
            (anchored, None) => anchored,
        };
        if let Some(anchored) = anchored {
            self.world = anchored.then(self.world);
        }
        (
            Transform2D::translate(rect.x, rect.y).then(self.world),
            clips,
        )
    }
}

#[derive(Clone, Copy)]
pub(super) struct PointerHit {
    pub(super) at: Point,
    revision: u64,
    pub(super) target: Option<NodeId>,
}

#[derive(Default)]
pub(super) struct SceneState {
    encoded_paint: bool,
    pub(super) emission_contexts: RefCell<Vec<Option<CachedEmissionContext>>>,
    emit_generation: Cell<u64>,
    scroll_slots: RefCell<HashMap<RawId, ScrollSlot>>,
    scroll_active: RefCell<Vec<RawId>>,
    scroll_patches: u64,
    pub(super) last_hit: Cell<Option<PointerHit>>,
}

impl UiTree {
    pub fn set_encoded_paint(&mut self, enabled: bool) {
        if self.scene.encoded_paint != enabled {
            self.scene.encoded_paint = enabled;
            self.dirty.content_version += 1;
            self.invalidate_fill_changes();
        }
    }

    pub(crate) fn hit_at(
        &self,
        at: Point,
        find: impl FnOnce() -> Option<NodeId>,
    ) -> Option<NodeId> {
        let revision = self
            .topology
            .structure_epoch
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .wrapping_add(self.scroll_revision());
        if let Some(hit) = self.scene.last_hit.get()
            && hit.at == at
            && hit.revision == revision
        {
            return hit.target;
        }
        let target = find();
        self.scene.last_hit.set(Some(PointerHit {
            at,
            revision,
            target,
        }));
        target
    }

    pub fn visual_transform(&self, node: NodeId) -> Option<Transform2D> {
        self.transform_in(node, VisualSpace::ROOT)
    }

    pub fn presented_transform(&self, node: NodeId) -> Option<Transform2D> {
        self.transform_in(node, VisualSpace::presented(self))
    }

    pub(crate) fn presented_transparent(&self, node: NodeId) -> bool {
        self.timeline.presentation.transparent.contains(&node)
    }

    fn transform_in(&self, node: NodeId, space: VisualSpace<'_>) -> Option<Transform2D> {
        thread_local! {
            static PATH: RefCell<Vec<NodeId>> = const { RefCell::new(Vec::new()) };
        }
        let mut path = PATH.with(|path| std::mem::take(&mut *path.borrow_mut()));
        path.clear();
        let result = self.transform_along(node, &mut path, space);
        path.clear();
        PATH.with(|slot| *slot.borrow_mut() = path);
        result
    }

    fn transform_along(
        &self,
        node: NodeId,
        path: &mut Vec<NodeId>,
        mut space: VisualSpace<'_>,
    ) -> Option<Transform2D> {
        let mut current = Some(node);
        while let Some(id) = current {
            path.push(id);
            if self.is_portal(id) {
                break;
            }
            current = self.get(id)?.parent;
        }
        let mut transform = Transform2D::IDENTITY;
        for &id in path.iter().rev() {
            let record = self.get(id)?;
            (transform, _) = space.enter(id, record, record.bounds?);
        }
        Some(transform)
    }

    pub fn pre_transform_rect(&self, node: NodeId) -> Option<Rect> {
        let mut rect = self.rect(node)?;
        let mut current = node;
        while !self.is_portal(current) {
            let Some(parent) = self.get(current)?.parent else {
                break;
            };
            if let NodeKind::Scroll(scroll) = &self.get(parent)?.kind {
                rect = rect.translate(-scroll.offset.x, -scroll.offset.y);
            }
            current = parent;
        }
        Some(rect)
    }

    pub fn visual_rect(&self, node: NodeId) -> Option<Rect> {
        let rect = self.rect(node)?;
        let transform = self.visual_transform(node)?;
        Some(Rect::from_edges(0.0, 0.0, rect.w, rect.h).transform(transform))
    }

    /// Scroll clamping target: content size if measured, else the viewport
    /// (offset forced to zero).
    fn scroll_max(&self, id: NodeId) -> Point {
        let rect = self.rect(id).map(|r| r.size()).unwrap_or(Size::ZERO);
        let content = self.content_size(id).unwrap_or(Size::ZERO);
        Point::new((content.w - rect.w).max(0.0), (content.h - rect.h).max(0.0))
    }

    #[must_use]
    pub fn scroll_limit(&self, id: NodeId) -> Point {
        self.scroll_max(id)
    }

    /// Scroll offset of a scroll node (`None` for unknown/non-scroll nodes).
    /// The collection driver reads this as the single source of truth for
    /// the visible window — virtualization follows actual scroll offsets,
    /// never shadow state.
    #[must_use]
    pub fn scroll_offset(&self, id: NodeId) -> Option<Point> {
        match self.nodes.get(id.raw()) {
            Some(rec) => match rec.kind {
                NodeKind::Scroll(ref s) => Some(s.offset),
                _ => None,
            },
            None => None,
        }
    }

    pub fn scroll_into_view(&mut self, node: NodeId) -> bool {
        let shift = |start: f32, end: f32, view_start: f32, view_end: f32| {
            if start < view_start {
                start - view_start
            } else if end > view_end {
                (end - view_end).min(start - view_start)
            } else {
                0.0
            }
        };
        let mut moved = false;
        let mut current = self.nodes.get(node.raw()).and_then(|record| record.parent);
        while let Some(ancestor) = current {
            if let (Some(offset), Some(view), Some(target)) = (
                self.scroll_offset(ancestor),
                self.visual_rect(ancestor),
                self.visual_rect(node),
            ) {
                let dx = shift(target.x, target.right(), view.x, view.right());
                let dy = shift(target.y, target.bottom(), view.y, view.bottom());
                if dx != 0.0 || dy != 0.0 {
                    moved |= self.scroll_to(ancestor, Point::new(offset.x + dx, offset.y + dy));
                }
            }
            current = self
                .nodes
                .get(ancestor.raw())
                .and_then(|record| record.parent);
        }
        moved
    }

    pub fn scroll_to(&mut self, id: NodeId, offset: Point) -> bool {
        let max = self.scroll_max(id);
        let clamped = Point::new(offset.x.clamp(0.0, max.x), offset.y.clamp(0.0, max.y));
        let applied = match self.nodes.get_mut(id.raw()) {
            Some(rec) => match rec.kind {
                NodeKind::Scroll(ref mut s) => {
                    if s.offset == clamped {
                        return false;
                    }
                    s.offset = clamped;
                    rec.dirty_paint = true;
                    true
                }
                _ => false,
            },
            None => false,
        };
        if applied {
            self.invalidate_region_layout(id);
            match self.scroll_stays_in_window(id, clamped) {
                true => {
                    self.scene.scroll_patches += 1;
                    self.dirty.content_version += 1;
                    self.invalidate_fill_changes();
                    let rev = self.dirty.content_version;
                    if let Some(rec) = self.nodes.get_mut(id.raw()) {
                        rec.paint_rev = rev;
                    }
                }
                false => self.touch_paint(id),
            }
        }
        applied
    }

    fn scroll_stays_in_window(&self, id: NodeId, offset: Point) -> bool {
        let generation = self.scene.emit_generation.get();
        self.scene
            .scroll_slots
            .borrow()
            .get(&id.raw())
            .is_some_and(|slot| {
                slot.generation == generation
                    && !slot.volatile
                    && rect_contains_rect(slot.window, slot.view.translate(offset.x, offset.y))
            })
    }

    #[must_use]
    pub fn scene_version(&self) -> u64 {
        self.dirty.content_version - self.scene.scroll_patches
    }

    #[must_use]
    pub fn scroll_revision(&self) -> u64 {
        self.scene.scroll_patches
    }

    #[must_use]
    pub fn scroll_translate_op(&self, node: NodeId) -> Option<u32> {
        let generation = self.scene.emit_generation.get();
        self.scene
            .scroll_slots
            .borrow()
            .get(&node.raw())
            .filter(|slot| slot.generation == generation)
            .map(|slot| slot.op)
    }

    pub fn scroll_translations(&self) -> Vec<(NodeId, DisplayItem)> {
        let generation = self.scene.emit_generation.get();
        self.scene
            .scroll_slots
            .borrow()
            .iter()
            .filter(|(_, slot)| slot.generation == generation)
            .filter_map(|(raw, _)| {
                let node = NodeId::from_raw(*raw);
                let offset = self.scroll_offset(node)?;
                Some((
                    node,
                    DisplayItem::PushTransform(Transform2D::translate(-offset.x, -offset.y)),
                ))
            })
            .collect()
    }

    pub fn emit_scene(&mut self) -> Vec<(NodeId, DisplayItem)> {
        self.scene
            .emission_contexts
            .borrow_mut()
            .resize(self.nodes.capacity_slots(), None);
        if !self.observe.prepaints.is_empty() {
            for node in self.traverse() {
                if let Some(callback) = self.observe.prepaints.get(&node.raw()) {
                    self.count_work(|work| work.observers_run += 1);
                    callback(self, node);
                }
            }
        }
        let mut out = Vec::with_capacity(self.layout.last_stats.scene_ops);
        let generation = self.scene.emit_generation.get() + 1;
        self.scene.emit_generation.set(generation);
        if let Some(root) = self.root {
            self.emit_node(
                root,
                Point::ZERO,
                None,
                None,
                Transform2D::IDENTITY,
                true,
                &mut out,
            );
        }
        for portal in &self.topology.portal_order {
            self.emit_node(
                *portal,
                Point::ZERO,
                None,
                None,
                Transform2D::IDENTITY,
                true,
                &mut out,
            );
        }
        self.scene
            .scroll_slots
            .borrow_mut()
            .retain(|_, slot| slot.generation == generation);
        self.layout.last_stats.scene_ops = out.len();
        self.layout.last_stats.content_version = self.dirty.content_version;
        self.dirty.paint_changes.clear();
        self.dirty.own_paint_changes.clear();
        self.dirty.paint_coverage = crate::incremental::PaintCoverage::Sparse;
        out
    }

    pub fn emit_dirty_fragments(&mut self) -> Result<SceneFragments, FullEmission> {
        if self.dirty.paint_coverage == crate::incremental::PaintCoverage::Full {
            return Err(FullEmission::MostNodesChanged);
        }
        if !self.observe.prepaints.is_empty() {
            return Err(FullEmission::PrepaintCallbacks);
        }
        if self.dirty.paint_changes.is_empty() {
            return Err(FullEmission::ChangeWithoutPaintMark);
        }
        self.emit_changed_nodes()
            .ok_or(FullEmission::NodeNotInScene)
    }

    fn emit_changed_nodes(&mut self) -> Option<SceneFragments> {
        let dirty = &self.dirty.paint_changes;
        let mut roots = Vec::new();
        for node in dirty.iter().copied() {
            let mut parent = self.get(node)?.parent;
            let mut covered = false;
            while let Some(id) = parent {
                if dirty.contains(&id) && !self.dirty.own_paint_changes.contains(&id) {
                    covered = true;
                    break;
                }
                parent = self.get(id)?.parent;
            }
            if !covered {
                roots.push(node);
            }
        }
        roots.sort_unstable_by_key(|node| (node.raw().index, node.raw().generation));
        let mut out = Vec::new();
        let mut nodes = Vec::new();
        let mut replacements = Vec::new();
        for node in roots {
            let context = self
                .scene
                .emission_contexts
                .borrow()
                .get(node.raw().index as usize)
                .copied()
                .flatten()
                .filter(|entry| {
                    entry.node == node && entry.epoch == self.scene.emit_generation.get()
                })?
                .context;
            let include_children = !self.dirty.own_paint_changes.contains(&node);
            let mut stack = vec![node];
            while let Some(id) = stack.pop() {
                nodes.push(id);
                if let Some(slot) = self
                    .scene
                    .emission_contexts
                    .borrow_mut()
                    .get_mut(id.raw().index as usize)
                {
                    *slot = None;
                }
                if include_children {
                    stack.extend(self.get(id)?.children.iter().copied());
                }
            }
            let start = out.len();
            self.emit_node(
                node,
                context.scrolled,
                context.clip,
                context.cull,
                context.transform,
                include_children,
                &mut out,
            );
            replacements.push((node, start..out.len()));
        }
        self.dirty.paint_changes.clear();
        self.dirty.own_paint_changes.clear();
        Some(SceneFragments {
            nodes,
            roots: replacements,
            items: out,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_node(
        &self,
        id: NodeId,
        scrolled: Point,
        clip: Option<Rect>,
        cull: Option<Rect>,
        inherited_transform: Transform2D,
        include_children: bool,
        out: &mut Vec<(NodeId, DisplayItem)>,
    ) {
        let Some(rec) = self.nodes.get(id.raw()) else {
            return;
        };
        {
            let mut contexts = self.scene.emission_contexts.borrow_mut();
            let index = id.raw().index as usize;
            if index >= contexts.len() {
                contexts.resize(index + 1, None);
            }
            contexts[index] = Some(crate::incremental::CachedEmissionContext {
                node: id,
                epoch: self.scene.emit_generation.get(),
                context: crate::incremental::EmissionContext {
                    scrolled,
                    clip,
                    cull,
                    transform: inherited_transform,
                },
            });
        }
        self.topology.visited.set(self.topology.visited.get() + 1);
        let Some(rect) = rec.bounds else {
            return;
        };
        let paint = match &rec.kind {
            NodeKind::Box(content) => content.paint_ref().into_owned(),
            _ => rec.paint().clone(),
        };
        let forced = self.timeline.groups.get(&id).copied().unwrap_or_default();
        let group_transform = paint
            .transform
            .or(forced.translate.then_some(Transform2D::IDENTITY));
        let group_opacity = paint.opacity.or(forced.opacity.then_some(1.0));
        let transform = group_transform.map(|transform| {
            Transform2D::translate(-rect.x, -rect.y)
                .then(transform)
                .then(Transform2D::translate(rect.x, rect.y))
        });
        let world = transform.map_or(inherited_transform, |transform| {
            transform.then(inherited_transform)
        });
        let visual_rect = rect.transform(world);
        let footprint = paint
            .shadows
            .iter()
            .fold(rect, |bounds, shadow| bounds.union(shadow.bounds(rect)));
        let footprint = paint.hsla_shadows.iter().fold(footprint, |bounds, shadow| {
            bounds.union(shadow.bounds(rect))
        });
        let footprint = if let Some(shadow) = paint.shadow {
            let pad = 3.0 * shadow.blur.max(0.0);
            footprint.union(Rect::from_edges(
                rect.x + shadow.dx - pad,
                rect.y + shadow.dy - pad,
                rect.right() + shadow.dx + pad,
                rect.bottom() + shadow.dy + pad,
            ))
        } else {
            footprint
        };
        let visual_footprint = footprint.transform(world);
        if cull.is_some_and(|cull| cull.intersect(visual_footprint).is_empty())
            && Some(id) != self.root
            && !paint.shadows.iter().any(|layer| !layer.inset)
            && !paint.hsla_shadows.iter().any(|layer| !layer.inset)
            && paint.shadow.is_none()
            && !matches!(&rec.kind, NodeKind::Canvas(_))
            && (paint.clip || matches!(&rec.kind, NodeKind::Scroll(_)) || rec.children.is_empty())
        {
            return;
        }
        let start = out.len();
        if let Some(transform) = transform {
            out.push((id, DisplayItem::PushTransform(transform)));
        }
        if let Some(pulse) = paint.quad_pulse {
            out.push((id, DisplayItem::PushQuadPulse(pulse)));
        }
        if let Some(radius) = paint.content_blur {
            out.push((
                id,
                DisplayItem::PushContentBlur {
                    bounds: rect,
                    radius,
                },
            ));
        }
        if let Some(map) = paint.text_color_map {
            out.push((id, DisplayItem::PushTextColorMap(map)));
        }
        if let Some(map) = paint.hsl_text_color_map {
            out.push((id, DisplayItem::PushHslTextColorMap(map)));
        }
        if let Some(shimmer) = paint.hsl_text_shimmer {
            out.push((id, DisplayItem::PushHslTextShimmer(shimmer)));
        }
        let own_shimmer = paint.text_shimmer.filter(|_| rect.w > 0.0);
        if let Some(shimmer) = own_shimmer {
            out.push((id, DisplayItem::PushHslTextShimmer(shimmer.over(rect))));
        }
        if let Some(opacity) = group_opacity {
            out.push((id, DisplayItem::PushOpacity(opacity)));
        }
        let own_radius = paint.radius.resolve(rect.size());
        let corners = paint
            .corners
            .unwrap_or_else(|| aqua_core::geometry::CornerRadii::uniform(own_radius));
        for layer in paint.shadows.iter().filter(|layer| !layer.inset) {
            out.push((
                id,
                DisplayItem::Shadow {
                    bounds: rect,
                    corners,
                    layer: *layer,
                },
            ));
        }
        for layer in paint.hsla_shadows.iter().filter(|layer| !layer.inset) {
            out.push((
                id,
                DisplayItem::HslaShadow {
                    bounds: rect,
                    corners,
                    layer: *layer,
                },
            ));
        }
        if let Some(background) = paint.background_paint {
            out.push((
                id,
                DisplayItem::BackgroundPaint {
                    bounds: rect,
                    corners,
                    background,
                },
            ));
        }
        let native_fill = match &rec.kind {
            NodeKind::Box(content) if !self.scene.encoded_paint => content.srgba(),
            _ => None,
        };
        let shaped = paint.background_paint.is_some()
            || paint.hsla_border.is_some()
            || !paint.hsla_shadows.is_empty()
            || self.scene.encoded_paint
            || corners.top_left != corners.top_right
            || corners.top_left != corners.bottom_right
            || corners.top_left != corners.bottom_left
            || paint.border_widths.is_some()
            || paint.border_dashed;
        if let Some(fill) = native_fill {
            out.push((id, DisplayItem::SrgbaRect { bounds: rect, fill }));
        } else if shaped {
            if let Some(shadow) = paint.shadow {
                out.push((
                    id,
                    DisplayItem::Rect {
                        bounds: rect,
                        radius: corners.top_left,
                        fill: Oklch::TRANSPARENT,
                        border_width: 0.0,
                        border_color: Oklch::TRANSPARENT,
                        shadow: Some((shadow.dx, shadow.dy, shadow.blur, shadow.color)),
                    },
                ));
            }
            if let Some(fill) = paint.fill {
                out.push((
                    id,
                    DisplayItem::Quad {
                        bounds: rect,
                        corners,
                        fill,
                        border_widths: aqua_core::Insets::uniform(0.0),
                        border_color: Oklch::TRANSPARENT,
                        dashed: false,
                    },
                ));
            }
        } else {
            if paint.fill.is_some() || paint.border.is_some() || paint.shadow.is_some() {
                out.push((
                    id,
                    DisplayItem::Rect {
                        bounds: rect,
                        radius: paint.corners.map_or(own_radius, |r| r.top_left),
                        fill: paint.fill.unwrap_or(Oklch::TRANSPARENT),
                        border_width: if paint.shadows.is_empty() {
                            paint.border.map_or(0.0, |x| x.width)
                        } else {
                            0.0
                        },
                        border_color: paint.border.map_or(Oklch::TRANSPARENT, |x| x.color),
                        shadow: paint.shadow.map(|s| (s.dx, s.dy, s.blur, s.color)),
                    },
                ));
            }
        }
        for layer in paint.shadows.iter().filter(|layer| layer.inset) {
            out.push((
                id,
                DisplayItem::Shadow {
                    bounds: rect,
                    corners,
                    layer: *layer,
                },
            ));
        }
        for layer in paint.hsla_shadows.iter().filter(|layer| layer.inset) {
            out.push((
                id,
                DisplayItem::HslaShadow {
                    bounds: rect,
                    corners,
                    layer: *layer,
                },
            ));
        }
        let clips = paint.clip || matches!(&rec.kind, NodeKind::Scroll(_));
        let child_clip = if clips {
            Some(clip.map_or(visual_rect, |c| c.intersect(visual_rect)))
        } else {
            clip
        };
        let scroll_offset = match &rec.kind {
            NodeKind::Scroll(s) => Some(s.offset),
            _ => None,
        };
        let (child_world, child_cull) = match scroll_offset {
            Some(scroll) => {
                let child_world = Transform2D::translate(-scroll.x, -scroll.y).then(world);
                let visible = rect.translate(scroll.x, scroll.y);
                let overscan = (rect.h * 0.5).clamp(SCROLL_OVERSCAN_MIN, SCROLL_OVERSCAN_MAX);
                let generation = self.scene.emit_generation.get();
                let window = {
                    let mut slots = self.scene.scroll_slots.borrow_mut();
                    let window = slots
                        .get(&id.raw())
                        .map(|slot| slot.window)
                        .filter(|window| rect_contains_rect(*window, visible))
                        .unwrap_or_else(|| visible.inflate(overscan));
                    slots.insert(
                        id.raw(),
                        ScrollSlot {
                            view: rect,
                            window,
                            op: 0,
                            volatile: false,
                            generation,
                        },
                    );
                    window
                };
                (child_world, Some(window.transform(child_world)))
            }
            None => (
                world,
                match clips {
                    true => Some(cull.map_or(visual_rect, |c| c.intersect(visual_rect))),
                    false => cull,
                },
            ),
        };
        if clips {
            out.push((
                id,
                if let Some(clip_path) = &paint.clip_path {
                    DisplayItem::PushPathClip {
                        bounds: rect,
                        path: std::sync::Arc::new(aqua_core::vector::VectorPath {
                            commands_local: clip_path.fitted(rect.size()),
                            origin_window_logical: rect.origin(),
                            element_transform: Transform2D::IDENTITY,
                            style: aqua_core::vector::PathPaint::Fill {
                                rule: aqua_core::vector::FillRule::NonZero,
                            },
                            background: aqua_core::BackgroundPaint::Solid(aqua_core::Hsla {
                                h: 0.0,
                                s: 0.0,
                                l: 1.0,
                                a: 1.0,
                            }),
                        }),
                    }
                } else if self.scene.encoded_paint {
                    encoded_clip(rect, corners, &paint, self.layout.pixel_scale)
                } else if shaped {
                    DisplayItem::PushRoundedClip {
                        bounds: rect,
                        corners,
                    }
                } else {
                    DisplayItem::PushClip {
                        bounds: rect,
                        radius: corners.top_left,
                    }
                },
            ));
        }
        if let Some(scroll) = scroll_offset {
            if let Some(slot) = self.scene.scroll_slots.borrow_mut().get_mut(&id.raw()) {
                slot.op = (out.len() - start) as u32;
            }
            out.push((
                id,
                DisplayItem::PushTransform(Transform2D::translate(-scroll.x, -scroll.y)),
            ));
        }
        match &rec.kind {
            NodeKind::Box(_) | NodeKind::Scroll(_) => {}
            NodeKind::Text(t) => {
                let raw_color = if t.is_placeholder() {
                    t.hsla_placeholder_color.or_else(|| {
                        if t.placeholder_color.is_some() || t.hsl_placeholder_color.is_some() {
                            None
                        } else {
                            t.text_style.hsla_color.map(|[h, s, l, a]| aqua_core::Hsla {
                                h,
                                s,
                                l,
                                a,
                            })
                        }
                    })
                } else {
                    t.text_style
                        .hsla_color
                        .map(|[h, s, l, a]| aqua_core::Hsla { h, s, l, a })
                };
                let source_color = if t.is_placeholder() {
                    t.hsl_placeholder_color.or_else(|| {
                        if t.placeholder_color.is_some() || t.hsla_placeholder_color.is_some() {
                            None
                        } else {
                            t.text_style.hsl_color.map(
                                |[hue_degrees, saturation, lightness, alpha]| {
                                    aqua_core::HslTextColor {
                                        hue_degrees,
                                        saturation,
                                        lightness,
                                        alpha,
                                    }
                                },
                            )
                        }
                    })
                } else {
                    t.text_style
                        .hsl_color
                        .map(|[hue_degrees, saturation, lightness, alpha]| {
                            aqua_core::HslTextColor {
                                hue_degrees,
                                saturation,
                                lightness,
                                alpha,
                            }
                        })
                };
                if let Some(color) = raw_color {
                    out.push((id, DisplayItem::PushHslTextColor(color)));
                }
                if let Some(color) = source_color {
                    out.push((id, DisplayItem::PushSourceHslTextColor(color)));
                }
                if !t.is_placeholder() && !t.text_opacity.is_empty() {
                    out.push((id, DisplayItem::PushTextOpacity(t.text_opacity.clone())));
                }
                out.push((
                    id,
                    DisplayItem::Text {
                        at: {
                            let padding = self
                                .padding(id)
                                .expect("invariant: a painted text node has a laid-out record");
                            [rect.x + padding.left, rect.y + padding.top]
                        },
                        gradient: paint.text_gradient.map(|gradient| (gradient, rect)),
                        run: TextRun {
                            id: self.run_id_for(id),
                            revision: t.revision(),
                        },
                        color: t.color,
                        opacity: 1.0,
                    },
                ));
                if !t.is_placeholder() && !t.text_opacity.is_empty() {
                    out.push((id, DisplayItem::PopTextOpacity));
                }
                if source_color.is_some() {
                    out.push((id, DisplayItem::PopSourceHslTextColor));
                }
                if raw_color.is_some() {
                    out.push((id, DisplayItem::PopHslTextColor));
                }
            }
            NodeKind::Media(m) => {
                if let Some(image) = &m.image {
                    let nonuniform = self.scene.encoded_paint
                        || corners.top_left != corners.top_right
                        || corners.top_left != corners.bottom_right
                        || corners.top_left != corners.bottom_left;
                    if nonuniform {
                        out.push((
                            id,
                            DisplayItem::PushRoundedClip {
                                bounds: rect,
                                corners,
                            },
                        ));
                    }
                    out.push((
                        id,
                        DisplayItem::Image {
                            bounds: rect,
                            layer: media_layer(image.id()),
                            fit: m.fit,
                            position: m.position,
                            source: m.source,
                            opacity: m.opacity,
                            rounded_clip: if nonuniform { 0.0 } else { corners.top_left },
                        },
                    ));
                    if nonuniform {
                        out.push((id, DisplayItem::PopClip));
                    }
                }
            }
            NodeKind::Canvas(c) => {
                if let Some((pid, painter)) = c
                    .painter
                    .and_then(|pid| self.canvas.painters.get(&pid).map(|painter| (pid, painter)))
                {
                    let ops = match &painter.callback {
                        CanvasPainter::Legacy(paint) => {
                            paint(rect.translate(-scrolled.x, -scrolled.y))
                        }
                        CanvasPainter::ScrollStable(paint) => paint(rect),
                        CanvasPainter::Context(paint) => {
                            let corners = [
                                rect.origin(),
                                Point::new(rect.right(), rect.y),
                                Point::new(rect.x, rect.bottom()),
                                Point::new(rect.right(), rect.bottom()),
                            ]
                            .map(|point| world.apply(point));
                            let min_x = corners
                                .iter()
                                .map(|point| point.x)
                                .fold(f32::INFINITY, f32::min);
                            let max_x = corners
                                .iter()
                                .map(|point| point.x)
                                .fold(f32::NEG_INFINITY, f32::max);
                            let min_y = corners
                                .iter()
                                .map(|point| point.y)
                                .fold(f32::INFINITY, f32::min);
                            let max_y = corners
                                .iter()
                                .map(|point| point.y)
                                .fold(f32::NEG_INFINITY, f32::max);
                            let bounds = Rect::from_edges(min_x, min_y, max_x, max_y);
                            let viewport = Rect::from_origin_size(
                                Point::ZERO,
                                self.layout.last_viewport.unwrap_or(Size::ZERO),
                            );
                            let clip =
                                child_clip.map_or(viewport, |active| viewport.intersect(active));
                            paint(CanvasPaintContext {
                                bounds,
                                clip,
                                node: id,
                                painter: pid,
                                token: painter.token.clone(),
                                deferred: &self.canvas.deferred_actions,
                            })
                        }
                    };
                    let scroll_canceled = scrolled != Point::ZERO
                        && !matches!(painter.callback, CanvasPainter::ScrollStable(_));
                    if scroll_canceled {
                        for active in self.scene.scroll_active.borrow().iter() {
                            if let Some(slot) = self.scene.scroll_slots.borrow_mut().get_mut(active)
                            {
                                slot.volatile = true;
                            }
                        }
                    }
                    let cancel = scroll_canceled && !ops.is_empty();
                    if cancel {
                        out.push((
                            id,
                            DisplayItem::PushTransform(Transform2D::translate(
                                scrolled.x, scrolled.y,
                            )),
                        ));
                    }
                    out.extend(ops.into_iter().map(|op| (id, op)));
                    if cancel {
                        out.push((id, DisplayItem::PopTransform));
                    }
                }
            }
            NodeKind::Viewport3D(v) => {
                if let Some(layer) = v.layer {
                    out.push((
                        id,
                        DisplayItem::External {
                            bounds: rect,
                            layer,
                            opacity: 1.0,
                            rounded_clip: 0.0,
                        },
                    ));
                }
            }
        }
        let child_scrolled = match scroll_offset {
            Some(scroll) => Point::new(scrolled.x + scroll.x, scrolled.y + scroll.y),
            None => scrolled,
        };
        if scroll_offset.is_some() {
            self.scene.scroll_active.borrow_mut().push(id.raw());
        }
        let children = match include_children {
            true => rec.children.as_slice(),
            false => &[],
        };
        for &child in children {
            if !self.is_portal(child) {
                self.emit_node(
                    child,
                    child_scrolled,
                    child_clip,
                    child_cull,
                    child_world,
                    true,
                    out,
                );
            }
        }
        if scroll_offset.is_some() {
            self.scene.scroll_active.borrow_mut().pop();
            out.push((id, DisplayItem::PopTransform));
        }
        if clips {
            out.push((id, DisplayItem::PopClip));
        }
        if shaped {
            if let Some(border) = paint.hsla_border {
                out.push((
                    id,
                    DisplayItem::HslaBorder {
                        bounds: rect,
                        corners,
                        widths: border.widths,
                        color: border.color,
                        dashed: border.dashed,
                    },
                ));
            }
            if let Some(border) = paint.border {
                out.push((
                    id,
                    DisplayItem::Quad {
                        bounds: rect,
                        corners,
                        fill: Oklch::TRANSPARENT,
                        border_widths: paint
                            .border_widths
                            .unwrap_or_else(|| aqua_core::Insets::uniform(border.width)),
                        border_color: border.color,
                        dashed: paint.border_dashed,
                    },
                ));
            }
        } else if !paint.shadows.is_empty()
            && let Some(border) = paint.border
        {
            out.push((
                id,
                DisplayItem::Rect {
                    bounds: rect,
                    radius: paint.corners.map_or(own_radius, |r| r.top_left),
                    fill: Oklch::TRANSPARENT,
                    border_width: border.width,
                    border_color: border.color,
                    shadow: None,
                },
            ));
        }
        if self.semantics.focused == Some(id)
            && !self.is_disabled(id)
            && self.link_focus().is_none_or(|(node, _)| node != id)
        {
            let emit_ring = |out: &mut Vec<(NodeId, DisplayItem)>,
                             bounds: Rect,
                             ring_corners: aqua_core::CornerRadii,
                             ring_radius: f32,
                             ring: crate::style::Border| {
                out.push((
                    id,
                    if self.scene.encoded_paint {
                        DisplayItem::Quad {
                            bounds,
                            corners: ring_corners,
                            fill: Oklch::TRANSPARENT,
                            border_widths: aqua_core::Insets::uniform(ring.width),
                            border_color: ring.color,
                            dashed: false,
                        }
                    } else {
                        DisplayItem::Rect {
                            bounds,
                            radius: ring_radius,
                            fill: Oklch::TRANSPARENT,
                            border_width: ring.width,
                            border_color: ring.color,
                            shadow: None,
                        }
                    },
                ));
            };
            match paint.focus_ring {
                crate::style::FocusRing::Custom(ring) if self.is_focus_visible(id) => {
                    emit_ring(out, rect, corners, own_radius, ring);
                }
                crate::style::FocusRing::Auto if rec.focusable && self.is_focus_visible(id) => {
                    let ring = self.control_theme.focus_ring();
                    let (bounds, radius, corners) = if self
                        .control_skins
                        .get(&id)
                        .is_some_and(|skin| skin.is_checkbox())
                        && let Some(indicator) =
                            rec.children.first().and_then(|child| self.get(*child))
                        && let Some(bounds) = indicator.bounds
                    {
                        let radius = indicator.paint().radius.resolve(bounds.size());
                        (bounds, radius, aqua_core::CornerRadii::uniform(radius))
                    } else {
                        (rect, own_radius, corners)
                    };
                    let expand = |radius: f32| radius + ring.width;
                    let outer = aqua_core::CornerRadii {
                        top_left: expand(corners.top_left),
                        top_right: expand(corners.top_right),
                        bottom_left: expand(corners.bottom_left),
                        bottom_right: expand(corners.bottom_right),
                    };
                    emit_ring(out, bounds.inflate(ring.width), outer, expand(radius), ring);
                }
                crate::style::FocusRing::Auto
                | crate::style::FocusRing::Custom(_)
                | crate::style::FocusRing::None => {}
            }
        }
        if group_opacity.is_some() {
            out.push((id, DisplayItem::PopOpacity));
        }
        if paint.text_color_map.is_some() {
            out.push((id, DisplayItem::PopTextColorMap));
        }
        if own_shimmer.is_some() {
            out.push((id, DisplayItem::PopHslTextColorMap));
        }
        if paint.hsl_text_shimmer.is_some() {
            out.push((id, DisplayItem::PopHslTextColorMap));
        }
        if paint.hsl_text_color_map.is_some() {
            out.push((id, DisplayItem::PopHslTextColorMap));
        }
        if paint.content_blur.is_some() {
            out.push((id, DisplayItem::PopContentBlur));
        }
        if paint.quad_pulse.is_some() {
            out.push((id, DisplayItem::PopQuadPulse));
        }
        if transform.is_some() {
            out.push((id, DisplayItem::PopTransform));
        }
    }
}
