use std::sync::Arc;

use aqua_core::geometry::{Point, Transform2D};
use aqua_core::hash::FastMap;

use crate::damage::DamageTracker;
use crate::scene::{DisplayItem, NodeId, Rect, Scene, TextRun};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextExtent(pub Rect);

impl TextExtent {
    #[must_use]
    pub fn placed(self, at: [f32; 2]) -> Rect {
        self.0.translate(at[0], at[1])
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Paint(Rect),
    Group,
    Structural,
    Unmeasured,
    Pop,
}

#[derive(Clone, Debug)]
struct Entry {
    revision: u64,
    kind: Kind,
    groups: Arc<[NodeId]>,
    world: Transform2D,
    clip: Option<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct GroupInfo {
    extent: Rect,
    dirty: bool,
    start: usize,
    end: usize,
    closed: bool,
}

#[derive(Clone, Copy, Debug)]
struct EntryPatch {
    id: NodeId,
    revision: u64,
    kind: Kind,
    old_kind: Kind,
}

#[derive(Clone, Debug, Default)]
pub struct FootprintPatch {
    updates: Vec<EntryPatch>,
}

#[derive(Clone, Debug, Default)]
pub struct Footprints {
    struct_version: u64,
    order: Vec<NodeId>,
    entries: FastMap<NodeId, Entry>,
    groups: FastMap<NodeId, GroupInfo>,
    unmeasured: usize,
}

struct Open {
    id: NodeId,
    start: usize,
    transform: Transform2D,
    extent: Rect,
}

fn empty() -> Rect {
    Rect {
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    }
}

fn transformed(rect: Rect, transform: Transform2D) -> Rect {
    let corners = [
        Point::new(rect.x, rect.y),
        Point::new(rect.right(), rect.y),
        Point::new(rect.x, rect.bottom()),
        Point::new(rect.right(), rect.bottom()),
    ]
    .map(|corner| transform.apply(corner));
    let fold = |pick: fn(Point) -> f32, merge: fn(f32, f32) -> f32, seed: f32| {
        corners
            .iter()
            .fold(seed, |acc, corner| merge(acc, pick(*corner)))
    };
    Rect::from_edges(
        fold(|p| p.x, f32::min, f32::INFINITY),
        fold(|p| p.y, f32::min, f32::INFINITY),
        fold(|p| p.x, f32::max, f32::NEG_INFINITY),
        fold(|p| p.y, f32::max, f32::NEG_INFINITY),
    )
}

fn is_group_open(item: &DisplayItem) -> bool {
    matches!(
        item,
        DisplayItem::PushTransform(_)
            | DisplayItem::PushOpacity(_)
            | DisplayItem::PushTextColorMap(_)
            | DisplayItem::PushHslTextColorMap(_)
            | DisplayItem::PushHslTextShimmer(_)
            | DisplayItem::PushHslTextColor(_)
            | DisplayItem::PushTextOpacity(_)
            | DisplayItem::PushHslaTextSelection(_)
            | DisplayItem::PushSourceHslTextColor(_)
            | DisplayItem::PushQuadPulse(_)
            | DisplayItem::PushSpin(_)
    )
}

fn is_group_close(item: &DisplayItem) -> bool {
    matches!(
        item,
        DisplayItem::PopTransform
            | DisplayItem::PopOpacity
            | DisplayItem::PopTextColorMap
            | DisplayItem::PopHslTextColorMap
            | DisplayItem::PopHslTextColor
            | DisplayItem::PopTextOpacity
            | DisplayItem::PopHslaTextSelection
            | DisplayItem::PopSourceHslTextColor
            | DisplayItem::PopQuadPulse
            | DisplayItem::PopSpin
    )
}

fn clip_bounds(item: &DisplayItem) -> Option<Rect> {
    match item {
        DisplayItem::PushClip { bounds, .. }
        | DisplayItem::PushRoundedClip { bounds, .. }
        | DisplayItem::PushPathClip { bounds, .. }
        | DisplayItem::PushContentMask { bounds } => Some(*bounds),
        _ => None,
    }
}

fn clipped(rect: Rect, clip: Option<Rect>) -> Rect {
    clip.map_or(rect, |clip| rect.intersect(clip))
}

fn local_rect(item: &DisplayItem, ink: &mut dyn FnMut(&TextRun) -> Option<TextExtent>) -> Kind {
    match item {
        DisplayItem::Text { at, run, .. } => {
            ink(run).map_or(Kind::Unmeasured, |extent| Kind::Paint(extent.placed(*at)))
        }
        DisplayItem::SvgMask { bounds, .. } => Kind::Paint(*bounds),
        DisplayItem::TransformedSvg {
            bounds, transform, ..
        } => {
            let center = bounds.center();
            let w = bounds.w * transform.scale.x.abs();
            let h = bounds.h * transform.scale.y.abs();
            Kind::Paint(Rect {
                x: center.x + transform.translation.x - w * 0.5,
                y: center.y + transform.translation.y - h * 0.5,
                w,
                h,
            })
        }
        other => match other.bounds() {
            Some(rect) => Kind::Paint(rect),
            None if is_group_close(other)
                || matches!(other, DisplayItem::PopClip | DisplayItem::PopContentBlur) =>
            {
                Kind::Pop
            }
            None => Kind::Structural,
        },
    }
}

impl Footprints {
    pub fn of_scene(scene: &Scene, ink: &dyn Fn(&TextRun) -> Option<TextExtent>) -> Self {
        let mut lookup = |run: &TextRun| ink(run);
        Self::of_scene_mut(scene, &mut lookup)
    }

    pub fn of_scene_mut(
        scene: &Scene,
        ink: &mut dyn FnMut(&TextRun) -> Option<TextExtent>,
    ) -> Self {
        let mut out = Footprints {
            struct_version: scene.struct_version(),
            order: Vec::with_capacity(scene.len()),
            entries: FastMap::with_capacity_and_hasher(scene.len(), Default::default()),
            groups: FastMap::default(),
            unmeasured: 0,
        };
        let mut stack: Vec<Open> = Vec::new();
        let mut clips: Vec<Rect> = Vec::new();
        let mut chain: Arc<[NodeId]> = Arc::from([]);
        let mut chain_depth = 0usize;
        for (pos, (id, item)) in scene.ordered().enumerate() {
            out.order.push(id);
            let revision = scene.item_revision(id).unwrap_or(0);
            if chain_depth != stack.len()
                || chain
                    .iter()
                    .zip(&stack)
                    .any(|(chained, open)| *chained != open.id)
            {
                chain = stack.iter().map(|open| open.id).collect();
                chain_depth = stack.len();
            }
            let chain = Arc::clone(&chain);
            let world = stack
                .last()
                .map_or(Transform2D::IDENTITY, |open| open.transform);
            let clip = clips.last().copied();
            if let Some(bounds) = clip_bounds(item) {
                clips.push(clipped(transformed(bounds, world), clip));
            } else if matches!(item, DisplayItem::PopClip) {
                clips.pop();
            }
            let kind = match is_group_open(item) {
                true => {
                    let own = match item {
                        DisplayItem::PushTransform(local) => local.then(world),
                        _ => world,
                    };
                    stack.push(Open {
                        id,
                        start: pos,
                        transform: own,
                        extent: empty(),
                    });
                    Kind::Group
                }
                false if is_group_close(item) => {
                    if let Some(open) = stack.pop() {
                        out.groups.insert(
                            open.id,
                            GroupInfo {
                                extent: open.extent,
                                dirty: false,
                                start: open.start,
                                end: pos,
                                closed: true,
                            },
                        );
                        if let Some(parent) = stack.last_mut() {
                            parent.extent = parent.extent.union(open.extent);
                        }
                    }
                    Kind::Pop
                }
                false => match local_rect(item, ink) {
                    Kind::Paint(rect) => {
                        let placed = clipped(transformed(rect, world), clip);
                        if let Some(top) = stack.last_mut() {
                            top.extent = top.extent.union(placed);
                        }
                        Kind::Paint(placed)
                    }
                    Kind::Unmeasured => {
                        out.unmeasured += 1;
                        Kind::Unmeasured
                    }
                    other => other,
                },
            };
            out.entries.insert(
                id,
                Entry {
                    revision,
                    kind,
                    groups: chain,
                    world,
                    clip,
                },
            );
        }
        let end = out.order.len();
        for open in stack.drain(..).rev() {
            out.groups.insert(
                open.id,
                GroupInfo {
                    extent: open.extent,
                    dirty: false,
                    start: open.start,
                    end,
                    closed: false,
                },
            );
        }
        out
    }

    #[must_use]
    pub fn struct_version(&self) -> u64 {
        self.struct_version
    }

    #[must_use]
    pub fn awaits_text(&self) -> bool {
        self.unmeasured > 0
    }

    pub fn prepare_patch(
        &self,
        scene: &Scene,
        dirty_positions: &[usize],
        ink: &mut dyn FnMut(&TextRun) -> Option<TextExtent>,
    ) -> Option<FootprintPatch> {
        if self.struct_version != scene.struct_version() || self.order.len() != scene.len() {
            return None;
        }
        let mut updates = Vec::with_capacity(dirty_positions.len());
        for &pos in dirty_positions {
            let (id, item) = scene.item_at(pos)?;
            let prior = self.entries.get(&id)?;
            if !matches!(prior.kind, Kind::Paint(_) | Kind::Unmeasured) {
                return None;
            }
            if is_group_open(item) || is_group_close(item) || clip_bounds(item).is_some() {
                return None;
            }
            if prior
                .groups
                .iter()
                .any(|group| self.groups.get(group).is_none_or(|info| !info.closed))
            {
                return None;
            }
            let revision = scene.item_revision(id).unwrap_or(0);
            if prior.revision == revision {
                continue;
            }
            let kind = match local_rect(item, ink) {
                Kind::Paint(rect) => {
                    Kind::Paint(clipped(transformed(rect, prior.world), prior.clip))
                }
                Kind::Unmeasured => Kind::Unmeasured,
                Kind::Group | Kind::Structural | Kind::Pop => return None,
            };
            updates.push(EntryPatch {
                id,
                revision,
                kind,
                old_kind: prior.kind,
            });
        }
        Some(FootprintPatch { updates })
    }

    pub fn apply_patch(&mut self, patch: FootprintPatch) {
        for update in patch.updates {
            let Some(entry) = self.entries.get_mut(&update.id) else {
                continue;
            };
            let bounds_changed = entry.kind != update.kind;
            match (entry.kind, update.kind) {
                (Kind::Unmeasured, Kind::Paint(_)) => self.unmeasured -= 1,
                (Kind::Paint(_), Kind::Unmeasured) => self.unmeasured += 1,
                _ => {}
            }
            entry.revision = update.revision;
            entry.kind = update.kind;
            if bounds_changed {
                for &group_id in entry.groups.iter() {
                    if let Some(info) = self.groups.get_mut(&group_id) {
                        info.dirty = true;
                    }
                }
            }
        }
    }

    #[must_use]
    pub fn group(&self, id: NodeId) -> Option<Rect> {
        let info = self.groups.get(&id)?;
        if !info.dirty {
            return Some(info.extent);
        }
        let start = info.start.saturating_add(1).min(self.order.len());
        let end = info.end.min(self.order.len());
        Some(
            self.order[start..end]
                .iter()
                .filter_map(|child| match self.entries.get(child)?.kind {
                    Kind::Paint(rect) => Some(rect),
                    _ => None,
                })
                .fold(empty(), Rect::union),
        )
    }

    #[must_use]
    pub fn item(&self, id: NodeId) -> Option<Rect> {
        match self.entries.get(&id)?.kind {
            Kind::Paint(rect) => Some(rect),
            _ => None,
        }
    }

    fn revision(&self, id: NodeId) -> Option<u64> {
        self.entries.get(&id).map(|entry| entry.revision)
    }
}

fn param_changed(group: NodeId, this: &Footprints, other: &Footprints) -> bool {
    match (this.revision(group), other.revision(group)) {
        (Some(a), Some(b)) => a != b,
        _ => true,
    }
}

fn covered(entry: &Entry, this: &Footprints, other: &Footprints) -> bool {
    entry
        .groups
        .iter()
        .any(|group| param_changed(*group, this, other))
}

impl DamageTracker {
    pub fn record_patch(&mut self, patch: &FootprintPatch) {
        for update in &patch.updates {
            let old = match update.old_kind {
                Kind::Paint(old) => Some(old),
                _ => None,
            };
            match update.kind {
                Kind::Unmeasured => self.record_optional(None, old),
                Kind::Paint(rect) => self.record_optional(Some(rect), old),
                Kind::Group | Kind::Structural | Kind::Pop => {
                    self.invalidate_full(crate::damage::InvalidationReason::StructuralChanged);
                }
            }
        }
    }

    pub fn record_scene_diff(&mut self, before: &Footprints, after: &Footprints) {
        for (id, entry) in &after.entries {
            match entry.kind {
                Kind::Group => {
                    if param_changed(*id, after, before) {
                        self.record_optional(after.group(*id), before.group(*id));
                    }
                }
                Kind::Pop => {}
                Kind::Unmeasured => {
                    let old = before.entries.get(id).and_then(|prior| match prior.kind {
                        Kind::Paint(old) if !covered(prior, before, after) => Some(old),
                        _ => None,
                    });
                    self.record_optional(None, old);
                }
                Kind::Structural => {
                    let unchanged = before
                        .entries
                        .get(id)
                        .is_some_and(|prior| prior.revision == entry.revision);
                    if !unchanged {
                        self.invalidate_full(crate::damage::InvalidationReason::StructuralChanged);
                    }
                }
                Kind::Paint(rect) => {
                    let prior = before.entries.get(id);
                    let same = prior.is_some_and(|prior| {
                        prior.revision == entry.revision && prior.kind == entry.kind
                    });
                    if same {
                        continue;
                    }
                    let new = (!covered(entry, after, before)).then_some(rect);
                    let old = prior.and_then(|prior| match prior.kind {
                        Kind::Paint(old) if !covered(prior, before, after) => Some(old),
                        _ => None,
                    });
                    self.record_optional(new, old);
                }
            }
        }
        for (id, entry) in &before.entries {
            if after.entries.contains_key(id) {
                continue;
            }
            match entry.kind {
                Kind::Group => self.record_optional(None, before.group(*id)),
                Kind::Paint(rect) if !covered(entry, before, after) => {
                    self.record_optional(None, Some(rect));
                }
                Kind::Structural => {
                    self.invalidate_full(crate::damage::InvalidationReason::StructuralChanged);
                }
                _ => {}
            }
        }
    }

    fn record_optional(&mut self, new: Option<Rect>, old: Option<Rect>) {
        let painted = |rect: Option<Rect>| rect.filter(|rect| !rect.is_empty());
        match (painted(new), painted(old)) {
            (Some(new), old) => self.record_rect_change(new, old),
            (None, Some(old)) => self.record_rect_change(old, None),
            (None, None) => {}
        }
    }
}
