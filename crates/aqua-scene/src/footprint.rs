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
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Extent {
    Measured(Rect),
    Unmeasured,
}

impl Extent {
    fn union(self, other: Self) -> Self {
        match (self, other) {
            (Self::Measured(a), Self::Measured(b)) => Self::Measured(a.union(b)),
            (Self::Unmeasured, _) | (_, Self::Unmeasured) => Self::Unmeasured,
        }
    }

    fn measured(self) -> Option<Rect> {
        match self {
            Self::Measured(rect) => Some(rect),
            Self::Unmeasured => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Footprints {
    entries: FastMap<NodeId, Entry>,
    groups: FastMap<NodeId, Extent>,
}

struct Open {
    id: NodeId,
    transform: Transform2D,
    extent: Extent,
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

fn local_rect(item: &DisplayItem, ink: &dyn Fn(&TextRun) -> Option<TextExtent>) -> Kind {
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
        let mut out = Footprints {
            entries: FastMap::with_capacity_and_hasher(scene.len(), Default::default()),
            groups: FastMap::default(),
        };
        let mut stack: Vec<Open> = Vec::new();
        let mut chain: Arc<[NodeId]> = Arc::from([]);
        let mut chain_depth = 0usize;
        for (id, item) in scene.ordered() {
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
            let kind = match is_group_open(item) {
                true => {
                    let own = match item {
                        DisplayItem::PushTransform(local) => local.then(world),
                        _ => world,
                    };
                    stack.push(Open {
                        id,
                        transform: own,
                        extent: Extent::Measured(empty()),
                    });
                    Kind::Group
                }
                false if is_group_close(item) => {
                    if let Some(open) = stack.pop() {
                        out.groups.insert(open.id, open.extent);
                        if let Some(parent) = stack.last_mut() {
                            parent.extent = parent.extent.union(open.extent);
                        }
                    }
                    Kind::Pop
                }
                false => match local_rect(item, ink) {
                    Kind::Paint(rect) => {
                        let placed = transformed(rect, world);
                        if let Some(top) = stack.last_mut() {
                            top.extent = top.extent.union(Extent::Measured(placed));
                        }
                        Kind::Paint(placed)
                    }
                    Kind::Unmeasured => {
                        if let Some(top) = stack.last_mut() {
                            top.extent = Extent::Unmeasured;
                        }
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
                },
            );
        }
        for open in stack.drain(..).rev() {
            out.groups.insert(open.id, open.extent);
        }
        out
    }

    #[must_use]
    pub fn group(&self, id: NodeId) -> Option<Rect> {
        self.groups.get(&id).and_then(|extent| extent.measured())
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
    pub fn record_scene_diff(&mut self, before: &Footprints, after: &Footprints) {
        for (id, entry) in &after.entries {
            match entry.kind {
                Kind::Group => {
                    if param_changed(*id, after, before) {
                        self.record_group(after.groups.get(id), before.groups.get(id));
                    }
                }
                Kind::Pop => {}
                Kind::Structural | Kind::Unmeasured => {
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
                Kind::Group => self.record_group(None, before.groups.get(id)),
                Kind::Paint(rect) if !covered(entry, before, after) => {
                    self.record_optional(None, Some(rect));
                }
                Kind::Structural | Kind::Unmeasured => {
                    self.invalidate_full(crate::damage::InvalidationReason::StructuralChanged);
                }
                _ => {}
            }
        }
    }

    fn record_group(&mut self, new: Option<&Extent>, old: Option<&Extent>) {
        match (new, old) {
            (Some(Extent::Unmeasured), _) | (_, Some(Extent::Unmeasured)) => {
                self.invalidate_full(crate::damage::InvalidationReason::EffectParamChanged);
            }
            (new, old) => self.record_optional(
                new.and_then(|extent| extent.measured()),
                old.and_then(|extent| extent.measured()),
            ),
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
