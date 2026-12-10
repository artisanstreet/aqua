use aqua_core::geometry::{Point, Transform2D};
use aqua_core::hash::FastMap;
use aqua_core::NodeId;
use aqua_core::{DisplayItem, Rect, Size};
use aqua_scene::{DamageTracker, Footprints, Scene, TextExtent};
use aqua_text::{RunId, SharedRuns};
use aqua_transport::LayerKey;

use super::lift::{layer_key, swept};

const MAX_REGIONS: usize = 8;
const ANTIALIAS_PAD: f32 = 1.0;
const OVERHANG_PAD: f32 = 6.0;
const OVERHANG_RATIO: f32 = 0.15;
const BLUR_EDGE_PAD: f32 = 2.0;
const FULL_AREA_RATIO: f32 = 0.75;

#[derive(Clone, Debug, PartialEq)]
pub enum Plan {
    Full,
    Regions(Vec<Rect>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Viewport {
    width: f32,
    height: f32,
    scale: f32,
}

#[derive(Debug, Default)]
pub struct DamagePlanner {
    committed: Option<Footprints>,
    staged: Option<Footprints>,
    viewport: Option<Viewport>,
    staged_viewport: Option<Viewport>,
    committed_revision: Option<u64>,
    staged_revision: Option<u64>,
    traits: Option<(u64, SceneTraits)>,
    seen: FastMap<NodeId, u64>,
    lifted: Vec<LayerKey>,
    staged_lifted: Option<Vec<LayerKey>>,
}

#[derive(Debug, Default)]
struct SceneTraits {
    animated: Vec<Rect>,
    exact_animated: Vec<Rect>,
    moving: Vec<MotionReach>,
    shapes: Vec<ShapeReach>,
    blurs: Vec<Rect>,
}

#[derive(Clone, Copy, Debug)]
struct MotionReach {
    layer: Option<LayerKey>,
    reach: Rect,
}

#[derive(Clone, Copy, Debug)]
struct Spinning {
    key: LayerKey,
    center: Point,
    painted: Option<Rect>,
}

#[derive(Clone, Copy, Debug)]
struct ShapeReach {
    id: NodeId,
    reach: Rect,
}

impl SceneTraits {
    fn animated(&self, steady: &[LayerKey]) -> Vec<Rect> {
        self.moving
            .iter()
            .filter(|reach| reach.layer.is_none_or(|layer| !steady.contains(&layer)))
            .map(|reach| reach.reach)
            .chain(self.animated.iter().copied())
            .collect()
    }

    fn moving_shapes(&self, last: LastLowering<'_>) -> Vec<Rect> {
        self.shapes
            .iter()
            .filter(|shape| last.moving_shapes.contains(&shape.id))
            .map(|shape| shape.reach)
            .collect()
    }

    fn blur(&mut self, bounds: Rect, clips: &[Option<Rect>]) {
        self.blurs.push(bounds.inflate(BLUR_EDGE_PAD));
        for clip in clips.iter().flatten() {
            if !self.blurs.contains(clip) {
                self.blurs.push(*clip);
            }
        }
    }
}

fn backdrop(item: &DisplayItem) -> Option<Rect> {
    match item {
        DisplayItem::BackdropBlur { bounds, .. }
        | DisplayItem::BackdropBlurRounded { bounds, .. }
        | DisplayItem::BackdropBlurPath {
            transformed_window_logical_bounds: bounds,
            ..
        }
        | DisplayItem::PushContentBlur { bounds, .. } => Some(*bounds),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LastLowering<'a> {
    pub settled: bool,
    pub moving_shapes: &'a [NodeId],
    pub lifted: &'a [LayerKey],
}

impl LastLowering<'static> {
    pub const SETTLED: Self = Self {
        settled: true,
        moving_shapes: &[],
        lifted: &[],
    };
}

pub(super) fn transformed(rect: Rect, transform: Transform2D) -> Rect {
    let corners = [
        Point::new(rect.x, rect.y),
        Point::new(rect.right(), rect.y),
        Point::new(rect.x, rect.bottom()),
        Point::new(rect.right(), rect.bottom()),
    ]
    .map(|corner| transform.apply(corner));
    let edge = |pick: fn(Point) -> f32, merge: fn(f32, f32) -> f32, seed: f32| {
        corners
            .iter()
            .fold(seed, |found, corner| merge(found, pick(*corner)))
    };
    Rect::from_edges(
        edge(|p| p.x, f32::min, f32::INFINITY),
        edge(|p| p.y, f32::min, f32::INFINITY),
        edge(|p| p.x, f32::max, f32::NEG_INFINITY),
        edge(|p| p.y, f32::max, f32::NEG_INFINITY),
    )
}

#[derive(Clone, Debug)]
struct Space {
    base: Transform2D,
    worlds: Vec<Transform2D>,
    clips: Vec<Option<Rect>>,
}

impl Space {
    fn of_scene() -> Self {
        Self {
            base: Transform2D::IDENTITY,
            worlds: Vec::new(),
            clips: Vec::new(),
        }
    }

    fn inside(&self) -> Self {
        Self {
            base: self.local().then(self.base),
            worlds: Vec::new(),
            clips: self.clips.clone(),
        }
    }

    fn local(&self) -> Transform2D {
        self.worlds.last().copied().unwrap_or(Transform2D::IDENTITY)
    }

    fn place(&self, rect: Rect) -> Rect {
        transformed(transformed(rect, self.local()), self.base)
    }

    fn place_point(&self, point: Point) -> Point {
        self.base.apply(self.local().apply(point))
    }

    fn enter(&mut self, item: &DisplayItem) -> bool {
        match item {
            DisplayItem::PushTransform(local) => self.worlds.push(local.then(self.local())),
            DisplayItem::PopTransform => {
                self.worlds.pop();
            }
            DisplayItem::PushClip { bounds, radius } => {
                let placed = (*radius > 0.0).then(|| self.place(*bounds));
                self.clips.push(placed);
            }
            DisplayItem::PushRoundedClip { bounds, .. }
            | DisplayItem::PushPathClip { bounds, .. } => {
                let placed = self.place(*bounds);
                self.clips.push(Some(placed));
            }
            DisplayItem::PushContentMask { .. } => self.clips.push(None),
            DisplayItem::PopClip => {
                self.clips.pop();
            }
            _ => return false,
        }
        true
    }
}

fn pulsed(item: &DisplayItem) -> bool {
    matches!(
        item,
        DisplayItem::Quad { .. } | DisplayItem::BackgroundPaint { .. } | DisplayItem::HslaBorder { .. }
    )
}

fn traits_of(scene: &Scene, ink: &FastMap<u64, Option<TextExtent>>) -> SceneTraits {
    let mut traits = SceneTraits::default();
    let mut space = Space::of_scene();
    let mut pulses: Vec<LayerKey> = Vec::new();
    let mut spins: Vec<Spinning> = Vec::new();
    let mut maps: Vec<Option<Rect>> = Vec::new();
    for (id, item) in scene.ordered() {
        if space.enter(item) {
            continue;
        }
        match item {
            DisplayItem::PushSpin(spin) => {
                spins.push(Spinning {
                    key: layer_key(id),
                    center: space.place_point(spin.center),
                    painted: None,
                });
                continue;
            }
            DisplayItem::PopSpin => {
                if let Some(spun) = spins.pop()
                    && let Some(painted) = spun.painted
                {
                    let reach = swept(painted, spun.center);
                    match spins.last_mut() {
                        Some(outer) => {
                            outer.painted =
                                Some(outer.painted.map_or(reach, |rect| rect.union(reach)));
                        }
                        None => traits.moving.push(MotionReach {
                            layer: pulses.is_empty().then_some(spun.key),
                            reach,
                        }),
                    }
                }
                continue;
            }
            _ => {}
        }
        if let Some(spun) = spins.last_mut()
            && let Some(bounds) = item.bounds()
        {
            let placed = space.place(bounds);
            spun.painted = Some(spun.painted.map_or(placed, |rect| rect.union(placed)));
        }
        match item {
            DisplayItem::PushQuadPulse(_) => pulses.push(layer_key(id)),
            DisplayItem::PopQuadPulse => {
                pulses.pop();
            }
            DisplayItem::PushHslTextColorMap(_) => maps.push(None),
            DisplayItem::PushHslTextShimmer(shimmer) => {
                maps.push(Some(space.place(shimmer.map.bounds)));
            }
            DisplayItem::PopHslTextColorMap => {
                maps.pop();
            }
            DisplayItem::Quad { bounds, .. }
            | DisplayItem::BackgroundPaint { bounds, .. }
            | DisplayItem::HslaBorder { bounds, .. }
                if !pulses.is_empty() =>
            {
                traits.moving.push(MotionReach {
                    layer: match (pulses.as_slice(), spins.is_empty()) {
                        ([only], true) => Some(*only),
                        _ => None,
                    },
                    reach: space.place(*bounds),
                });
            }
            DisplayItem::Shader {
                bounds,
                animated: true,
                ..
            } => {
                traits.exact_animated.push(space.place(*bounds));
            }
            DisplayItem::Shape {
                bounds,
                damage,
                program,
                target,
                ..
            } => {
                let output = (program.paint)(*bounds, *target, &program.parameters);
                let mut painted = space.inside();
                for item in &output {
                    if painted.enter(item) {
                        continue;
                    }
                    if let Some(blurred) = backdrop(item) {
                        traits.blur(painted.place(blurred), &painted.clips);
                    }
                }
                let swept = maps.iter().any(Option::is_some)
                    && output
                        .iter()
                        .any(|item| matches!(item, DisplayItem::Text { .. }));
                let reach = space.place(bounds.union(*damage));
                match swept || (!pulses.is_empty() && output.iter().any(pulsed)) {
                    true => traits.animated.push(reach),
                    false => traits.shapes.push(ShapeReach { id, reach }),
                }
            }
            DisplayItem::Text { at, run, .. } => {
                if let Some(map) = maps.iter().rev().find_map(|map| *map) {
                    let swept = ink
                        .get(&run.id)
                        .copied()
                        .flatten()
                        .map_or(map, |extent| space.place(extent.placed(*at)).union(map));
                    traits.animated.push(swept);
                }
            }
            other => {
                if let Some(blurred) = backdrop(other) {
                    traits.blur(space.place(blurred), &space.clips);
                }
            }
        }
    }
    traits
}

pub(super) fn ink_extents(scene: &Scene, runs: &SharedRuns) -> FastMap<u64, Option<TextExtent>> {
    let mut extents: FastMap<u64, Option<TextExtent>> = FastMap::default();
    let guard = runs.lock();
    for (_, item) in scene.ordered() {
        let DisplayItem::Text { run, .. } = item else {
            continue;
        };
        extents.entry(run.id).or_insert_with(|| {
            guard.resolve(RunId(run.id)).and_then(|handle| {
                let scale = handle.layout.scale();
                handle.layout.laid_out_shared().map(|laid| {
                    let (width, height) = (laid.size.0 / scale, laid.size.1 / scale);
                    let pad = OVERHANG_PAD + OVERHANG_RATIO * height;
                    TextExtent(Rect {
                        x: -pad,
                        y: -pad,
                        w: width + 2.0 * pad,
                        h: height + 2.0 * pad,
                    })
                })
            })
        });
    }
    extents
}

fn pixel_rect(rect: Rect, frame: Rect, pad: f32) -> Option<Rect> {
    let padded = Rect::from_edges(
        (rect.x - pad).floor(),
        (rect.y - pad).floor(),
        (rect.right() + pad).ceil(),
        (rect.bottom() + pad).ceil(),
    );
    let clipped = padded.intersect(frame);
    (clipped.w > 0.0 && clipped.h > 0.0).then_some(clipped)
}

impl DamagePlanner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn plan(
        &mut self,
        scene: &Scene,
        runs: &SharedRuns,
        size: Size,
        scale: f32,
        last: LastLowering<'_>,
    ) -> Plan {
        let viewport = Viewport {
            width: size.w,
            height: size.h,
            scale,
        };
        let revision = scene.revision();
        if crate::profile::enabled() {
            self.note_changes(scene);
        }
        let steady: Vec<LayerKey> = last
            .lifted
            .iter()
            .filter(|key| self.lifted.contains(key))
            .copied()
            .collect();
        self.staged_lifted = Some(last.lifted.to_vec());
        let unchanged = last.settled
            && self.committed.is_some()
            && self.viewport == Some(viewport)
            && self.committed_revision == Some(revision);
        match (unchanged, self.traits.as_ref()) {
            (true, Some((cached, traits))) if *cached == revision => {
                self.staged = None;
                self.staged_viewport = None;
                self.staged_revision = None;
                return diff(
                    None,
                    viewport,
                    &traits.blurs,
                    &traits.animated(&steady),
                    &traits.exact_animated,
                    &traits.moving_shapes(last),
                );
            }
            _ => {}
        }
        let ink = ink_extents(scene, runs);
        let after = Footprints::of_scene(scene, &|run| ink.get(&run.id).copied().flatten());
        let traits = traits_of(scene, &ink);
        let plan = match (&self.committed, self.viewport) {
            (Some(before), Some(previous)) if previous == viewport => diff(
                Some((before, &after)),
                viewport,
                &traits.blurs,
                &traits.animated(&steady),
                &traits.exact_animated,
                &traits.moving_shapes(last),
            ),
            (Some(_), Some(_)) => full_because(|| "the viewport changed".to_owned()),
            _ => full_because(|| "no committed baseline: first frame or invalidated".to_owned()),
        };
        self.staged = Some(after);
        self.staged_viewport = Some(viewport);
        self.staged_revision = Some(revision);
        self.traits = Some((revision, traits));
        plan
    }

    pub fn repaint_bounds(&self, region: Rect) -> Rect {
        let Some(viewport) = self.staged_viewport.or(self.viewport) else {
            return region;
        };
        let Some((_, traits)) = &self.traits else {
            return region;
        };
        let scale = viewport.scale;
        let frame = Rect {
            x: 0.0,
            y: 0.0,
            w: viewport.width * scale,
            h: viewport.height * scale,
        };
        let zones: Vec<Rect> = traits
            .blurs
            .iter()
            .map(|zone| {
                Rect::from_edges(
                    (zone.x * scale).floor(),
                    (zone.y * scale).floor(),
                    (zone.right() * scale).ceil(),
                    (zone.bottom() * scale).ceil(),
                )
                .intersect(frame)
            })
            .collect();
        let mut damage = vec![region];
        absorb_blur_zones(&mut damage, &zones);
        damage
            .into_iter()
            .reduce(Rect::union)
            .unwrap_or(region)
            .intersect(frame)
    }

    fn note_changes(&mut self, scene: &Scene) {
        let mut changed: Vec<String> = Vec::new();
        let mut count = 0usize;
        let mut now: FastMap<NodeId, u64> = FastMap::default();
        for (id, item) in scene.ordered() {
            let revision = scene.item_revision(id).unwrap_or(0);
            now.insert(id, revision);
            if self.seen.get(&id) != Some(&revision) {
                count += 1;
                if changed.len() < 4 {
                    let text = format!("{item:?}");
                    changed.push(text.chars().take(70).collect());
                }
            }
        }
        let removed = self.seen.keys().filter(|id| !now.contains_key(id)).count();
        self.seen = now;
        crate::profile::note(|| format!("changed={count} removed={removed} first={changed:?}"));
    }

    pub fn commit(&mut self) {
        if let Some(staged) = self.staged.take() {
            self.committed = Some(staged);
            self.viewport = self.staged_viewport.take();
            self.committed_revision = self.staged_revision.take();
        }
        if let Some(lifted) = self.staged_lifted.take() {
            self.lifted = lifted;
        }
    }

    pub fn invalidate(&mut self) {
        self.committed = None;
        self.viewport = None;
        self.staged = None;
        self.staged_viewport = None;
        self.committed_revision = None;
        self.staged_revision = None;
        self.traits = None;
        self.lifted.clear();
        self.staged_lifted = None;
    }
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

fn absorb_blur_zones(damage: &mut Vec<Rect>, zones: &[Rect]) -> bool {
    let mut absorbed = vec![false; zones.len()];
    loop {
        let mut grew = false;
        for (zone, taken) in zones.iter().zip(absorbed.iter_mut()) {
            if !*taken
                && damage
                    .iter()
                    .copied()
                    .reduce(Rect::union)
                    .is_some_and(|rect| overlaps(rect, *zone))
            {
                damage.push(*zone);
                *taken = true;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    absorbed.contains(&true)
}

pub(super) fn full_because(reason: impl FnOnce() -> String) -> Plan {
    crate::profile::note(|| format!("damage full: {}", reason()));
    Plan::Full
}

fn diff(
    changes: Option<(&Footprints, &Footprints)>,
    viewport: Viewport,
    blurs: &[Rect],
    animated: &[Rect],
    exact_animated: &[Rect],
    moving_shapes: &[Rect],
) -> Plan {
    let physical = Rect {
        x: 0.0,
        y: 0.0,
        w: (viewport.width * viewport.scale).round().max(1.0),
        h: (viewport.height * viewport.scale).round().max(1.0),
    };
    let mut tracker = DamageTracker::new(viewport.scale);
    tracker.set_frame_size(physical.w, physical.h);
    if let Some((before, after)) = changes {
        tracker.record_scene_diff(before, after);
    }
    let exact_only = changes.is_none()
        && animated.is_empty()
        && moving_shapes.is_empty()
        && !exact_animated.is_empty();
    animated
        .iter()
        .chain(exact_animated)
        .chain(moving_shapes)
        .for_each(|rect| tracker.record_rect_change(*rect, None));
    let mut set = tracker.take();
    let scale = viewport.scale;
    let widened = !set.full && {
        let zones: Vec<Rect> = blurs
            .iter()
            .map(|zone| Rect {
                x: zone.x * scale,
                y: zone.y * scale,
                w: zone.w * scale,
                h: zone.h * scale,
            })
            .collect();
        absorb_blur_zones(&mut set.damage, &zones)
    };
    let mostly_frame = widened
        && set
            .damage
            .iter()
            .copied()
            .reduce(Rect::union)
            .is_some_and(|bound| bound.w * bound.h > physical.w * physical.h * FULL_AREA_RATIO);
    match (set.full, mostly_frame) {
        (true, _) => full_because(|| format!("invalidated by {:?}", set.reasons)),
        (_, true) => {
            full_because(|| "damage widened by blur zones spans most of the frame".to_owned())
        }
        _ => {
            set.coalesce(MAX_REGIONS);
            let pad = match exact_only && !widened {
                true => 0.0,
                false => ANTIALIAS_PAD,
            };
            let rects: Vec<Rect> = set
                .damage
                .iter()
                .filter_map(|rect| pixel_rect(*rect, physical, pad))
                .collect();
            let covers_frame = rects.iter().any(|rect| {
                rect.x <= 0.0
                    && rect.y <= 0.0
                    && rect.right() >= physical.w
                    && rect.bottom() >= physical.h
            });
            match (rects.is_empty(), covers_frame) {
                (_, true) => full_because(|| "the damaged regions cover the frame".to_owned()),
                (true, false) => Plan::Regions(vec![Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 1.0,
                    h: 1.0,
                }]),
                (false, false) => Plan::Regions(rects),
            }
        }
    }
}
