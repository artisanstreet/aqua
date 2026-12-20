use std::sync::{Arc, MutexGuard};

use aqua_core::geometry::{Point, Transform2D};
use aqua_core::hash::FastMap;
use aqua_core::NodeId;
use aqua_core::{DisplayItem, Rect, Size};
use aqua_motion::Cycle;
use aqua_graph::Repaint;
use aqua_scene::{DamageTracker, FootprintPatch, Footprints, Scene, TextExtent};
use aqua_text::{RunId, RunRegistry, SharedRuns};
use aqua_transport::LayerKey;

use super::blur_zones::{BlurZone, DeviceZones};
use super::lift::{layer_key, swept};

const MAX_REGIONS: usize = 8;
const ANTIALIAS_PAD: f32 = 1.0;
const OVERHANG_PAD: f32 = 6.0;
const OVERHANG_RATIO: f32 = 0.15;
const BLUR_EDGE_PAD: f32 = 2.0;
pub(super) const FULL_AREA_RATIO: f32 = 0.75;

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

impl Viewport {
    fn frame(self) -> Rect {
        Rect {
            x: 0.0,
            y: 0.0,
            w: (self.width * self.scale).round().max(1.0),
            h: (self.height * self.scale).round().max(1.0),
        }
    }
}

#[derive(Debug)]
enum StagedFootprints {
    Full(Footprints),
    Patch(FootprintPatch),
}

#[derive(Debug)]
struct TraitsPatch {
    updates: Vec<(NodeId, NodeTrait)>,
    blurs: Option<Vec<BlurZone>>,
}

#[derive(Debug)]
enum StagedTraits {
    Full(Box<CachedTraits>),
    Patch(TraitsPatch),
}

#[derive(Debug, Default)]
pub struct DamagePlanner {
    committed: Option<Footprints>,
    staged: Option<StagedFootprints>,
    viewport: Option<Viewport>,
    staged_viewport: Option<Viewport>,
    committed_revision: Option<u64>,
    staged_revision: Option<u64>,
    committed_traits: Option<CachedTraits>,
    staged_traits: Option<StagedTraits>,
    seen: FastMap<NodeId, u64>,
    lifted: Vec<LayerKey>,
    staged_lifted: Option<Vec<LayerKey>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PulseContext {
    None,
    Single(LayerKey),
    Nested,
}

#[derive(Clone, Debug, PartialEq)]
struct ScopeEnv {
    world: Transform2D,
    clips: Arc<[Rect]>,
    pulse: PulseContext,
    shimmer: Option<Rect>,
    in_spin: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct NodeTrait {
    animated: Option<Rect>,
    exact_animated: Option<Rect>,
    moving: Option<MotionReach>,
    shape: Option<Rect>,
    blurs: Vec<BlurZone>,
}

#[derive(Debug, Default)]
struct CachedTraits {
    struct_version: u64,
    envs: Vec<ScopeEnv>,
    node_env: Vec<u32>,
    spin_moving: Vec<MotionReach>,
    animated: FastMap<NodeId, Rect>,
    exact_animated: FastMap<NodeId, Rect>,
    moving: FastMap<NodeId, MotionReach>,
    shapes: FastMap<NodeId, Rect>,
    blurs: FastMap<NodeId, Vec<BlurZone>>,
    blurs_flat: Vec<BlurZone>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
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

fn push_unique(list: &mut Vec<BlurZone>, zone: BlurZone) {
    if !list.contains(&zone) {
        list.push(zone);
    }
}

fn push_blur(
    list: &mut Vec<BlurZone>,
    blur: Blurred,
    worlds: [Transform2D; 2],
    clips: impl Iterator<Item = Rect>,
) {
    let bounds = worlds
        .into_iter()
        .fold(blur.bounds, transformed)
        .inflate(BLUR_EDGE_PAD);
    let within = clips.reduce(Rect::intersect);
    let shown = within.map_or(bounds, |within| bounds.intersect(within));
    if shown.is_empty() {
        return;
    }
    let upright = worlds
        .iter()
        .all(|world| world.is_axis_aligned() && world.a == world.d);
    let scale: f32 = worlds.iter().map(|world| world.a.abs()).product();
    let radius = blur.radius * scale;
    push_unique(
        list,
        match (blur.sampling, within) {
            (Sampling::Backdrop, _) if upright => BlurZone::Local {
                bounds: shown,
                radius,
            },
            (Sampling::Backdrop | Sampling::Shaped, Some(within)) => BlurZone::Sampled {
                bounds: shown,
                radius,
                within,
            },
            _ => BlurZone::Whole(shown),
        },
    );
}

fn flatten_blurs(
    committed: &FastMap<NodeId, Vec<BlurZone>>,
    patches: &[(NodeId, NodeTrait)],
) -> Vec<BlurZone> {
    let mut out = Vec::new();
    for (id, zones) in committed {
        if patches.iter().any(|(patched, _)| patched == id) {
            continue;
        }
        for &zone in zones {
            push_unique(&mut out, zone);
        }
    }
    for (_, updated) in patches {
        for &zone in &updated.blurs {
            push_unique(&mut out, zone);
        }
    }
    out
}

impl CachedTraits {
    fn animated(&self, steady: &[LayerKey]) -> Vec<Rect> {
        self.spin_moving
            .iter()
            .chain(self.moving.values())
            .filter(|reach| reach.layer.is_none_or(|layer| !steady.contains(&layer)))
            .map(|reach| reach.reach)
            .chain(self.animated.values().copied())
            .collect()
    }

    fn animated_patched(&self, steady: &[LayerKey], patches: &[(NodeId, NodeTrait)]) -> Vec<Rect> {
        if patches.is_empty() {
            return self.animated(steady);
        }
        let mut out: Vec<Rect> = self
            .spin_moving
            .iter()
            .filter(|reach| reach.layer.is_none_or(|layer| !steady.contains(&layer)))
            .map(|reach| reach.reach)
            .collect();
        for (id, reach) in &self.moving {
            if !patches.iter().any(|(patched, _)| patched == id)
                && reach.layer.is_none_or(|layer| !steady.contains(&layer))
            {
                out.push(reach.reach);
            }
        }
        for (id, &rect) in &self.animated {
            if !patches.iter().any(|(patched, _)| patched == id) {
                out.push(rect);
            }
        }
        for (_, updated) in patches {
            if let Some(reach) = updated.moving
                && reach.layer.is_none_or(|layer| !steady.contains(&layer))
            {
                out.push(reach.reach);
            }
            if let Some(rect) = updated.animated {
                out.push(rect);
            }
        }
        out
    }

    fn exact_animated_vec(&self) -> Vec<Rect> {
        self.exact_animated.values().copied().collect()
    }

    fn exact_animated_patched(&self, patches: &[(NodeId, NodeTrait)]) -> Vec<Rect> {
        if patches.is_empty() {
            return self.exact_animated_vec();
        }
        let mut out: Vec<Rect> = self
            .exact_animated
            .iter()
            .filter(|(id, _)| !patches.iter().any(|(patched, _)| patched == *id))
            .map(|(_, &rect)| rect)
            .collect();
        for (_, updated) in patches {
            if let Some(rect) = updated.exact_animated {
                out.push(rect);
            }
        }
        out
    }

    fn moving_shapes(&self, last: LastLowering<'_>) -> Vec<Rect> {
        last.moving_shapes
            .iter()
            .filter_map(|id| self.shapes.get(id).copied())
            .collect()
    }

    fn moving_shapes_patched(
        &self,
        last: LastLowering<'_>,
        patches: &[(NodeId, NodeTrait)],
    ) -> Vec<Rect> {
        if patches.is_empty() {
            return self.moving_shapes(last);
        }
        last.moving_shapes
            .iter()
            .filter_map(|id| {
                if let Some((_, updated)) = patches.iter().find(|(patched, _)| patched == id) {
                    updated.shape
                } else {
                    self.shapes.get(id).copied()
                }
            })
            .collect()
    }

    fn node_trait(&self, id: NodeId) -> NodeTrait {
        NodeTrait {
            animated: self.animated.get(&id).copied(),
            exact_animated: self.exact_animated.get(&id).copied(),
            moving: self.moving.get(&id).copied(),
            shape: self.shapes.get(&id).copied(),
            blurs: self.blurs.get(&id).cloned().unwrap_or_default(),
        }
    }

    fn set_node_trait(&mut self, id: NodeId, updated: NodeTrait) {
        match updated.animated {
            Some(rect) => {
                self.animated.insert(id, rect);
            }
            None => {
                self.animated.remove(&id);
            }
        }
        match updated.exact_animated {
            Some(rect) => {
                self.exact_animated.insert(id, rect);
            }
            None => {
                self.exact_animated.remove(&id);
            }
        }
        match updated.moving {
            Some(reach) => {
                self.moving.insert(id, reach);
            }
            None => {
                self.moving.remove(&id);
            }
        }
        match updated.shape {
            Some(rect) => {
                self.shapes.insert(id, rect);
            }
            None => {
                self.shapes.remove(&id);
            }
        }
        if updated.blurs.is_empty() {
            self.blurs.remove(&id);
        } else {
            self.blurs.insert(id, updated.blurs);
        }
    }

    fn prepare_patch(
        &self,
        scene: &Scene,
        dirty_positions: &[usize],
        ink: &mut InkCache<'_>,
    ) -> Option<TraitsPatch> {
        if self.struct_version != scene.struct_version() || self.node_env.len() != scene.len() {
            return None;
        }
        let mut updates = Vec::new();
        let mut blurs_changed = false;
        for &pos in dirty_positions {
            let (id, item) = scene.item_at(pos)?;
            let env_idx = *self.node_env.get(pos)?;
            if env_idx == u32::MAX || is_scope_item(item) {
                return None;
            }
            let env = &self.envs[env_idx as usize];
            if env.in_spin {
                return None;
            }
            let new_trait = eval_node_trait(item, env, ink);
            let old_trait = self.node_trait(id);
            if new_trait != old_trait {
                if new_trait.blurs != old_trait.blurs {
                    blurs_changed = true;
                }
                updates.push((id, new_trait));
            }
        }
        let blurs = blurs_changed.then(|| flatten_blurs(&self.blurs, &updates));
        Some(TraitsPatch { updates, blurs })
    }

    fn apply_patch(
        &mut self,
        updates: Vec<(NodeId, NodeTrait)>,
        staged_blurs: Option<Vec<BlurZone>>,
    ) {
        for (id, updated) in updates {
            self.set_node_trait(id, updated);
        }
        if let Some(blurs) = staged_blurs {
            self.blurs_flat = blurs;
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Sampling {
    Backdrop,
    Shaped,
    Content,
}

#[derive(Clone, Copy, Debug)]
struct Blurred {
    bounds: Rect,
    radius: f32,
    sampling: Sampling,
}

fn blurred(item: &DisplayItem) -> Option<Blurred> {
    match item {
        DisplayItem::BackdropBlur { bounds, radius } => Some(Blurred {
            bounds: *bounds,
            radius: *radius,
            sampling: Sampling::Backdrop,
        }),
        DisplayItem::BackdropBlurRounded { bounds, radius, .. }
        | DisplayItem::BackdropBlurPath {
            transformed_window_logical_bounds: bounds,
            radius,
            ..
        } => Some(Blurred {
            bounds: *bounds,
            radius: *radius,
            sampling: Sampling::Shaped,
        }),
        DisplayItem::PushContentBlur { bounds, radius } => Some(Blurred {
            bounds: *bounds,
            radius: *radius,
            sampling: Sampling::Content,
        }),
        _ => None,
    }
}

fn is_scope_item(item: &DisplayItem) -> bool {
    matches!(
        item,
        DisplayItem::PushTransform(_)
            | DisplayItem::PopTransform
            | DisplayItem::PushClip { .. }
            | DisplayItem::PushRoundedClip { .. }
            | DisplayItem::PushPathClip { .. }
            | DisplayItem::PushContentMask { .. }
            | DisplayItem::PopClip
            | DisplayItem::PushSpin(_)
            | DisplayItem::PopSpin
            | DisplayItem::PushQuadPulse(_)
            | DisplayItem::PopQuadPulse
            | DisplayItem::PushHslTextColorMap(_)
            | DisplayItem::PushHslTextShimmer(_)
            | DisplayItem::PopHslTextColorMap
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Motion {
    #[default]
    Animated,
    Reduced,
}

#[derive(Clone, Copy, Debug)]
pub struct LastLowering<'a> {
    pub settled: bool,
    pub moving_shapes: &'a [NodeId],
    pub lifted: &'a [LayerKey],
    pub refreshed: &'a [u64],
    pub motion: Motion,
}

impl LastLowering<'static> {
    pub const SETTLED: Self = Self {
        settled: true,
        moving_shapes: &[],
        lifted: &[],
        refreshed: &[],
        motion: Motion::Animated,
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
    clips: Vec<Rect>,
}

impl Space {
    fn of_scene() -> Self {
        Self {
            base: Transform2D::IDENTITY,
            worlds: Vec::new(),
            clips: Vec::new(),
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
            DisplayItem::PushClip { bounds, .. }
            | DisplayItem::PushRoundedClip { bounds, .. }
            | DisplayItem::PushPathClip { bounds, .. }
            | DisplayItem::PushContentMask { bounds } => {
                let placed = self.place(*bounds);
                self.clips.push(placed);
            }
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

fn eval_node_trait(item: &DisplayItem, env: &ScopeEnv, ink: &mut InkCache<'_>) -> NodeTrait {
    let mut out = NodeTrait::default();
    match item {
        DisplayItem::Quad { bounds, .. }
        | DisplayItem::BackgroundPaint { bounds, .. }
        | DisplayItem::HslaBorder { bounds, .. }
            if env.pulse != PulseContext::None =>
        {
            out.moving = Some(MotionReach {
                layer: match (env.pulse, env.in_spin) {
                    (PulseContext::Single(only), false) => Some(only),
                    _ => None,
                },
                reach: transformed(*bounds, env.world),
            });
        }
        DisplayItem::Shader {
            bounds,
            animated: true,
            ..
        } => {
            out.exact_animated = Some(transformed(*bounds, env.world));
        }
        DisplayItem::Shape {
            bounds,
            damage,
            program,
            target,
            ..
        } => {
            let output = (program.paint)(*bounds, *target, &program.parameters);
            let mut painted = Space {
                base: env.world,
                worlds: Vec::new(),
                clips: env.clips.to_vec(),
            };
            for child in &output {
                if painted.enter(child) {
                    continue;
                }
                if let Some(blur) = blurred(child) {
                    push_blur(
                        &mut out.blurs,
                        blur,
                        [painted.local(), painted.base],
                        painted.clips.iter().copied(),
                    );
                }
            }
            let swept = env.shimmer.is_some()
                && output
                    .iter()
                    .any(|child| matches!(child, DisplayItem::Text { .. }));
            let reach = transformed(bounds.union(*damage), env.world);
            match swept || (env.pulse != PulseContext::None && output.iter().any(pulsed)) {
                true => out.animated = Some(reach),
                false => out.shape = Some(reach),
            }
        }
        DisplayItem::Text { at, run, .. } => {
            if let Some(map) = env.shimmer {
                let swept = ink
                    .get(run.id)
                    .map_or(map, |extent| transformed(extent.placed(*at), env.world));
                out.animated = Some(swept);
            }
        }
        other => {
            if let Some(blur) = blurred(other) {
                push_blur(
                    &mut out.blurs,
                    blur,
                    [Transform2D::IDENTITY, env.world],
                    env.clips.iter().copied(),
                );
            }
        }
    }
    if env.pulse != PulseContext::None
        && out.moving.is_none()
        && super::lower::fades_with_pulse(item)
        && let Some(painted) = match item {
            DisplayItem::Text { at, run, .. } => ink.get(run.id).map(|extent| extent.placed(*at)),
            other => other.bounds(),
        }
    {
        out.moving = Some(MotionReach {
            layer: match (env.pulse, env.in_spin) {
                (PulseContext::Single(only), false) => Some(only),
                _ => None,
            },
            reach: transformed(painted, env.world),
        });
    }
    out
}

fn traits_of(scene: &Scene, ink: &mut InkCache<'_>) -> CachedTraits {
    let mut traits = CachedTraits {
        struct_version: scene.struct_version(),
        node_env: Vec::with_capacity(scene.len()),
        ..CachedTraits::default()
    };
    let mut space = Space::of_scene();
    let mut pulses: Vec<Option<LayerKey>> = Vec::new();
    let mut spins: Vec<Option<Spinning>> = Vec::new();
    let mut maps: Vec<Option<Rect>> = Vec::new();
    let mut current_env_idx: Option<u32> = None;

    for (id, item) in scene.ordered() {
        if space.enter(item) {
            current_env_idx = None;
            traits.node_env.push(u32::MAX);
            continue;
        }
        match item {
            DisplayItem::PushSpin(spin) => {
                let turning = Cycle::Turn {
                    period: f64::from(spin.period_ms) / 1000.0,
                }
                .moves();
                spins.push(turning.then(|| Spinning {
                    key: layer_key(id),
                    center: space.place_point(spin.center),
                    painted: None,
                }));
                current_env_idx = None;
                traits.node_env.push(u32::MAX);
                continue;
            }
            DisplayItem::PopSpin => {
                if let Some(Some(spun)) = spins.pop()
                    && let Some(painted) = spun.painted
                {
                    let reach = swept(painted, spun.center);
                    match spins.iter_mut().rev().flatten().next() {
                        Some(outer) => {
                            outer.painted =
                                Some(outer.painted.map_or(reach, |rect| rect.union(reach)));
                        }
                        None => traits.spin_moving.push(MotionReach {
                            layer: pulses.iter().all(Option::is_none).then_some(spun.key),
                            reach,
                        }),
                    }
                }
                current_env_idx = None;
                traits.node_env.push(u32::MAX);
                continue;
            }
            DisplayItem::PushQuadPulse(pulse) => {
                let breathing = Cycle::Pulse {
                    period: f64::from(pulse.period_ms) / 1000.0,
                    floor: pulse.min_opacity,
                }
                .moves();
                pulses.push(breathing.then(|| layer_key(id)));
                current_env_idx = None;
                traits.node_env.push(u32::MAX);
                continue;
            }
            DisplayItem::PopQuadPulse => {
                pulses.pop();
                current_env_idx = None;
                traits.node_env.push(u32::MAX);
                continue;
            }
            DisplayItem::PushHslTextColorMap(_) => {
                maps.push(None);
                current_env_idx = None;
                traits.node_env.push(u32::MAX);
                continue;
            }
            DisplayItem::PushHslTextShimmer(shimmer) => {
                let sweeping = Cycle::Sweep {
                    delay: shimmer.delay.as_secs_f64(),
                    duration: shimmer.duration.as_secs_f64(),
                }
                .moves();
                maps.push(sweeping.then(|| space.place(shimmer.map.bounds)));
                current_env_idx = None;
                traits.node_env.push(u32::MAX);
                continue;
            }
            DisplayItem::PopHslTextColorMap => {
                maps.pop();
                current_env_idx = None;
                traits.node_env.push(u32::MAX);
                continue;
            }
            _ => {}
        }
        if let Some(spun) = spins.iter_mut().rev().flatten().next()
            && let Some(bounds) = item.bounds()
        {
            let placed = space.place(bounds);
            spun.painted = Some(spun.painted.map_or(placed, |rect| rect.union(placed)));
        }
        let env_idx = match current_env_idx {
            Some(idx) => idx,
            None => {
                let env = ScopeEnv {
                    world: space.local(),
                    clips: space.clips.iter().copied().collect(),
                    pulse: {
                        let mut breathing = pulses.iter().flatten();
                        match (breathing.next(), breathing.next()) {
                            (None, _) => PulseContext::None,
                            (Some(only), None) => PulseContext::Single(*only),
                            (Some(_), Some(_)) => PulseContext::Nested,
                        }
                    },
                    shimmer: maps.iter().rev().find_map(|map| *map),
                    in_spin: spins.iter().any(Option::is_some),
                };
                let idx = traits.envs.len() as u32;
                traits.envs.push(env);
                current_env_idx = Some(idx);
                idx
            }
        };
        traits.node_env.push(env_idx);
        let node_trait = eval_node_trait(item, &traits.envs[env_idx as usize], ink);
        if node_trait != NodeTrait::default() {
            traits.set_node_trait(id, node_trait);
        }
    }
    traits.blurs_flat = flatten_blurs(&traits.blurs, &[]);
    traits
}

pub(super) struct InkCache<'a> {
    runs: &'a SharedRuns,
    guard: Option<MutexGuard<'a, RunRegistry>>,
    cache: FastMap<u64, Option<TextExtent>>,
}

impl<'a> InkCache<'a> {
    pub(super) fn new(runs: &'a SharedRuns) -> Self {
        Self {
            runs,
            guard: None,
            cache: FastMap::default(),
        }
    }

    pub(super) fn get(&mut self, run_id: u64) -> Option<TextExtent> {
        if let Some(&cached) = self.cache.get(&run_id) {
            return cached;
        }
        let guard = self.guard.get_or_insert_with(|| self.runs.lock());
        let extent = guard.resolve(RunId(run_id)).and_then(|handle| {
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
        });
        self.cache.insert(run_id, extent);
        extent
    }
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

enum DiffInput<'a> {
    None,
    Full(&'a Footprints, &'a Footprints),
    Patch(&'a FootprintPatch),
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
        let settled = last.settled
            && self
                .committed
                .as_ref()
                .is_some_and(|committed| !committed.awaits_text());
        let unchanged = settled
            && self.committed.is_some()
            && self.viewport == Some(viewport)
            && self.committed_revision == Some(revision);
        if unchanged
            && let Some(traits) = self.committed_traits.as_ref()
            && let Some(committed) = self.committed.as_ref()
        {
            self.staged = None;
            self.staged_traits = None;
            self.staged_viewport = None;
            self.staged_revision = None;
            return diff(
                DiffInput::None,
                viewport,
                &traits.blurs_flat,
                last.motion,
                &traits.animated(&steady),
                &traits.exact_animated_vec(),
                &[
                    traits.moving_shapes(last),
                    refreshed_footprints(scene, committed, last.refreshed),
                ]
                .concat(),
            );
        }

        if settled
            && self.viewport == Some(viewport)
            && let Some(before) = self.committed.as_ref()
            && let Some(committed_rev) = self.committed_revision
            && let Some(committed_traits) = self.committed_traits.as_ref()
            && before.struct_version() == scene.struct_version()
            && committed_traits.struct_version == scene.struct_version()
            && committed_traits.node_env.len() == scene.len()
        {
            let mut dirty = Vec::new();
            if scene.changed_since(committed_rev, |pos| dirty.push(pos)) {
                dirty.sort_unstable();
                dirty.dedup();
                let mut ink = InkCache::new(runs);
                if let Some(fp_patch) =
                    before.prepare_patch(scene, &dirty, &mut |run| ink.get(run.id))
                    && let Some(traits_patch) =
                        committed_traits.prepare_patch(scene, &dirty, &mut ink)
                {
                    let blurs = traits_patch
                        .blurs
                        .as_deref()
                        .unwrap_or(&committed_traits.blurs_flat);
                    let animated =
                        committed_traits.animated_patched(&steady, &traits_patch.updates);
                    let exact_animated =
                        committed_traits.exact_animated_patched(&traits_patch.updates);
                    let mut moving_shapes =
                        committed_traits.moving_shapes_patched(last, &traits_patch.updates);
                    moving_shapes.extend(refreshed_footprints(scene, before, last.refreshed));
                    let plan = diff(
                        DiffInput::Patch(&fp_patch),
                        viewport,
                        blurs,
                        last.motion,
                        &animated,
                        &exact_animated,
                        &moving_shapes,
                    );
                    self.staged = Some(StagedFootprints::Patch(fp_patch));
                    self.staged_traits = Some(StagedTraits::Patch(traits_patch));
                    self.staged_viewport = Some(viewport);
                    self.staged_revision = Some(revision);
                    return plan;
                }
            }
        }

        let mut ink = InkCache::new(runs);
        let after = Footprints::of_scene_mut(scene, &mut |run| ink.get(run.id));
        let traits = traits_of(scene, &mut ink);
        let plan = match (&self.committed, self.viewport) {
            (Some(before), Some(previous)) if previous == viewport => diff(
                DiffInput::Full(before, &after),
                viewport,
                &traits.blurs_flat,
                last.motion,
                &traits.animated(&steady),
                &traits.exact_animated_vec(),
                &[
                    traits.moving_shapes(last),
                    refreshed_footprints(scene, &after, last.refreshed),
                ]
                .concat(),
            ),
            (Some(_), Some(_)) => full_because(|| "the viewport changed".to_owned()),
            _ => full_because(|| "no committed baseline: first frame or invalidated".to_owned()),
        };
        self.staged = Some(StagedFootprints::Full(after));
        self.staged_traits = Some(StagedTraits::Full(Box::new(traits)));
        self.staged_viewport = Some(viewport);
        self.staged_revision = Some(revision);
        plan
    }

    pub fn repaint_bounds(&self, region: Rect) -> Rect {
        self.zones()
            .map_or(region, |zones| zones.repaint_bounds(region))
    }

    pub fn repaint(&self, shown: Rect) -> Repaint {
        self.zones()
            .map_or(Repaint::exactly(shown), |zones| zones.repaint(shown))
    }

    fn zones(&self) -> Option<DeviceZones> {
        let viewport = self.staged_viewport.or(self.viewport)?;
        let blurs = match self.staged_traits.as_ref() {
            Some(StagedTraits::Full(traits)) => &traits.blurs_flat,
            Some(StagedTraits::Patch(TraitsPatch {
                blurs: Some(blurs), ..
            })) => blurs,
            _ => &self.committed_traits.as_ref()?.blurs_flat,
        };
        Some(DeviceZones::of(blurs, viewport.scale, viewport.frame()))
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
        match self.staged.take() {
            Some(StagedFootprints::Full(staged)) => {
                self.committed = Some(staged);
                self.viewport = self.staged_viewport.take();
                self.committed_revision = self.staged_revision.take();
            }
            Some(StagedFootprints::Patch(patch)) => {
                if let Some(committed) = self.committed.as_mut() {
                    committed.apply_patch(patch);
                }
                self.viewport = self.staged_viewport.take();
                self.committed_revision = self.staged_revision.take();
            }
            None => {}
        }
        match self.staged_traits.take() {
            Some(StagedTraits::Full(traits)) => {
                self.committed_traits = Some(*traits);
            }
            Some(StagedTraits::Patch(TraitsPatch { updates, blurs })) => {
                if let Some(committed) = self.committed_traits.as_mut() {
                    committed.apply_patch(updates, blurs);
                }
            }
            None => {}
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
        self.committed_traits = None;
        self.staged_traits = None;
        self.lifted.clear();
        self.staged_lifted = None;
    }
}

fn refreshed_footprints(scene: &Scene, footprints: &Footprints, layers: &[u64]) -> Vec<Rect> {
    match layers.is_empty() {
        true => Vec::new(),
        false => scene
            .ordered()
            .filter(|(_, item)| match item {
                DisplayItem::Image { layer, .. } | DisplayItem::External { layer, .. } => {
                    layers.contains(layer)
                }
                _ => false,
            })
            .filter_map(|(id, _)| footprints.item(id))
            .collect(),
    }
}

pub(super) fn full_because(reason: impl FnOnce() -> String) -> Plan {
    crate::profile::note(|| format!("damage full: {}", reason()));
    Plan::Full
}

fn diff(
    changes: DiffInput<'_>,
    viewport: Viewport,
    blurs: &[BlurZone],
    motion: Motion,
    animated: &[Rect],
    exact_animated: &[Rect],
    moving_shapes: &[Rect],
) -> Plan {
    let (animated, exact_animated) = match motion {
        Motion::Animated => (animated, exact_animated),
        Motion::Reduced => (&[][..], &[][..]),
    };
    let physical = viewport.frame();
    let mut tracker = DamageTracker::new(viewport.scale);
    tracker.set_frame_size(physical.w, physical.h);
    let has_changes = !matches!(changes, DiffInput::None);
    match changes {
        DiffInput::None => {}
        DiffInput::Full(before, after) => tracker.record_scene_diff(before, after),
        DiffInput::Patch(patch) => tracker.record_patch(patch),
    }
    let exact_only = !has_changes
        && animated.is_empty()
        && moving_shapes.is_empty()
        && !exact_animated.is_empty();
    animated
        .iter()
        .chain(exact_animated)
        .chain(moving_shapes)
        .for_each(|rect| tracker.record_rect_change(*rect, None));
    let mut set = tracker.take();
    let widened =
        !set.full && DeviceZones::of(blurs, viewport.scale, physical).spread(&mut set.damage);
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
