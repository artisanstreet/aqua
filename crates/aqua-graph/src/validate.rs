use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use crate::analysis::{align_up, transient_of, Lifetime};
use crate::plan::{
    Barrier, FramePlan, LoadOp, PassKind, QuadInstance, ResourceState, ShaderId, ShadowInstance,
    TextureRef, TransientId,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanError {
    UnbalancedPop,
    UnclosedScope,
    UnknownTexture {
        pass: usize,
    },
    ReadBeforeWrite {
        pass: usize,
    },
    SurfaceRead {
        pass: usize,
    },
    PersistentWrite {
        pass: usize,
    },
    ReadWriteHazard {
        pass: usize,
    },
    ShaderMismatch {
        pass: usize,
    },
    BadBindings {
        pass: usize,
    },
    NonFiniteValue {
        pass: usize,
    },
    LoadOfUndefined {
        pass: usize,
    },
    BarrierMismatch {
        pass: usize,
    },
    MissingBarrier {
        pass: usize,
    },
    MissingAliasBarrier {
        texture: TransientId,
    },
    SurfaceNotPresented,
    TextureTooLarge {
        texture: TransientId,
    },
    HeapTooSmall,
    HeapMisaligned {
        texture: TransientId,
    },
    AliasOverlap {
        first: TransientId,
        second: TransientId,
    },
    NotTransformable,
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlanError::UnbalancedPop => write!(f, "pop without matching push"),
            PlanError::UnclosedScope => write!(f, "push without matching pop"),
            PlanError::NotTransformable => write!(
                f,
                "only quads, images and slug glyphs take a linear transform"
            ),
            PlanError::UnknownTexture { pass } => write!(f, "pass {pass} names an unknown texture"),
            PlanError::ReadBeforeWrite { pass } => {
                write!(f, "pass {pass} reads a texture nothing wrote yet")
            }
            PlanError::SurfaceRead { pass } => {
                write!(
                    f,
                    "pass {pass} reads the surface without being a copy or a blur downsample"
                )
            }
            PlanError::PersistentWrite { pass } => {
                write!(f, "pass {pass} writes a persistent texture")
            }
            PlanError::ReadWriteHazard { pass } => {
                write!(f, "pass {pass} reads and writes the same texture")
            }
            PlanError::ShaderMismatch { pass } => {
                write!(f, "pass {pass} uses a shader its kind cannot run")
            }
            PlanError::BadBindings { pass } => {
                write!(f, "pass {pass} declares the wrong reads or writes")
            }
            PlanError::NonFiniteValue { pass } => {
                write!(f, "pass {pass} carries a non-finite or out-of-range value")
            }
            PlanError::LoadOfUndefined { pass } => {
                write!(
                    f,
                    "pass {pass} loads a transient whose contents are undefined"
                )
            }
            PlanError::BarrierMismatch { pass } => {
                write!(
                    f,
                    "pass {pass} transitions a resource from a state it is not in"
                )
            }
            PlanError::MissingBarrier { pass } => {
                write!(
                    f,
                    "pass {pass} uses a resource in a state no barrier established"
                )
            }
            PlanError::MissingAliasBarrier { texture } => write!(
                f,
                "transient {} reuses heap memory without an aliasing barrier",
                texture.0
            ),
            PlanError::SurfaceNotPresented => {
                write!(f, "surface does not end in the present state")
            }
            PlanError::TextureTooLarge { texture } => {
                write!(
                    f,
                    "transient {} exceeds the maximum texture extent",
                    texture.0
                )
            }
            PlanError::HeapTooSmall => write!(f, "heap size does not cover every transient"),
            PlanError::HeapMisaligned { texture } => {
                write!(
                    f,
                    "transient {} is not aligned to the heap alignment",
                    texture.0
                )
            }
            PlanError::AliasOverlap { first, second } => write!(
                f,
                "transients {} and {} are live together on overlapping heap ranges",
                first.0, second.0
            ),
        }
    }
}

impl std::error::Error for PlanError {}

fn finite_rect(rect: aqua_core::geometry::Rect) -> bool {
    [rect.x, rect.y, rect.w, rect.h]
        .iter()
        .all(|v| v.is_finite())
        && rect.w >= 0.0
        && rect.h >= 0.0
}

const MAX_PASS_INPUTS: usize = 8;
const MAX_GROUPS: u32 = 65535;

fn finite_quad(instance: &QuadInstance) -> bool {
    finite_rect(instance.bounds)
        && instance.radius.is_finite()
        && instance.radius >= 0.0
        && instance.border_width.is_finite()
        && instance.border_width >= 0.0
        && instance.opacity.is_finite()
        && (0.0..=1.0).contains(&instance.opacity)
        && instance.clip.is_none_or(finite_rect)
        && instance.linear.is_invertible()
}

fn finite_shadow(instance: &ShadowInstance) -> bool {
    finite_rect(instance.bounds)
        && [
            instance.radius,
            instance.sigma,
            instance.spread,
            instance.offset[0],
            instance.offset[1],
        ]
        .iter()
        .all(|v| v.is_finite())
        && instance.radius >= 0.0
        && instance.sigma >= 0.0
        && instance.opacity.is_finite()
        && (0.0..=1.0).contains(&instance.opacity)
        && instance.clip.is_none_or(finite_rect)
}

fn same_textures(sources: impl Iterator<Item = TextureRef> + Clone, reads: &[TextureRef]) -> bool {
    sources.clone().all(|source| reads.contains(&source))
        && reads
            .iter()
            .all(|read| sources.clone().any(|source| source == *read))
}

fn check_kind(plan: &FramePlan, index: usize) -> Result<(), PlanError> {
    let pass = &plan.passes[index];
    let bad_bindings = PlanError::BadBindings { pass: index };
    let non_finite = PlanError::NonFiniteValue { pass: index };
    let single_target = pass.writes.len() == 1;
    match &pass.kind {
        PassKind::SrgbaSolids { bounds, fills } => {
            if !pass.reads.is_empty() || !single_target || bounds.len() != fills.len() {
                return Err(bad_bindings);
            }
            bounds
                .iter()
                .copied()
                .all(finite_rect)
                .then_some(())
                .ok_or(non_finite)
        }
        PassKind::Solids { instances } => {
            if !pass.reads.is_empty() || !single_target {
                return Err(bad_bindings);
            }
            instances
                .iter()
                .all(|instance| finite_rect(instance.bounds))
                .then_some(())
                .ok_or(non_finite)
        }
        PassKind::Instanced { shader, instances } => {
            if *shader != ShaderId::Quad {
                return Err(PlanError::ShaderMismatch { pass: index });
            }
            if !pass.reads.is_empty() || !single_target {
                return Err(bad_bindings);
            }
            instances
                .iter()
                .all(finite_quad)
                .then_some(())
                .ok_or(non_finite)
        }
        PassKind::Shadows { instances } => {
            if !pass.reads.is_empty() || !single_target {
                return Err(bad_bindings);
            }
            instances
                .iter()
                .all(finite_shadow)
                .then_some(())
                .ok_or(non_finite)
        }
        PassKind::Glyphs {
            atlas, instances, ..
        } => {
            if pass.reads.as_slice() != [TextureRef::Persistent(*atlas)] || !single_target {
                return Err(bad_bindings);
            }
            instances
                .iter()
                .all(|glyph| {
                    finite_rect(glyph.bounds)
                        && finite_rect(glyph.texels)
                        && (0.0..=1.0).contains(&glyph.opacity)
                        && glyph.clip.is_none_or(finite_rect)
                })
                .then_some(())
                .ok_or(non_finite)
        }
        PassKind::Images { instances } => {
            if !single_target {
                return Err(bad_bindings);
            }
            if !same_textures(
                instances.iter().flat_map(|image| {
                    std::iter::once(image.source).chain(image.mask.map(|mask| mask.source))
                }),
                &pass.reads,
            ) {
                return Err(bad_bindings);
            }
            instances
                .iter()
                .all(|image| {
                    finite_rect(image.bounds)
                        && finite_rect(image.texels)
                        && image.radius.is_finite()
                        && image.radius >= 0.0
                        && image.clip_radius.is_finite()
                        && image.clip_radius >= 0.0
                        && (0.0..=1.0).contains(&image.opacity)
                        && image.clip.is_none_or(finite_rect)
                        && image.linear.is_invertible()
                })
                .then_some(())
                .ok_or(non_finite)
        }
        PassKind::Slug {
            store, instances, ..
        } => {
            if pass.reads.as_slice() != [TextureRef::Persistent(*store)] || !single_target {
                return Err(bad_bindings);
            }
            instances
                .iter()
                .all(|glyph| {
                    glyph.origin.iter().all(|value| value.is_finite())
                        && glyph.linear.is_invertible()
                        && glyph.em_bounds.iter().all(|value| value.is_finite())
                        && (0.0..=1.0).contains(&glyph.opacity)
                        && glyph.clip.is_none_or(finite_rect)
                })
                .then_some(())
                .ok_or(non_finite)
        }
        PassKind::Fullscreen { shader, opacity } => {
            if *shader != ShaderId::LayerOver {
                return Err(PlanError::ShaderMismatch { pass: index });
            }
            if pass.reads.len() != 1 || !single_target {
                return Err(bad_bindings);
            }
            (opacity.is_finite() && (0.0..=1.0).contains(opacity))
                .then_some(())
                .ok_or(non_finite)
        }
        PassKind::Filter { shader, params } => {
            if !matches!(
                shader,
                ShaderId::BlurDown | ShaderId::BlurUp | ShaderId::ColorMatrix | ShaderId::Custom(_)
            ) {
                return Err(PlanError::ShaderMismatch { pass: index });
            }
            if pass.reads.len() != 1 || !single_target {
                return Err(bad_bindings);
            }
            (finite_rect(params.region)
                && params.values.iter().all(|v| v.is_finite())
                && params.matrix.is_finite())
            .then_some(())
            .ok_or(non_finite)
        }
        PassKind::Compute {
            shader,
            groups,
            params,
        } => {
            if !matches!(shader, ShaderId::Custom(_)) {
                return Err(PlanError::ShaderMismatch { pass: index });
            }
            if !single_target || pass.reads.len() > MAX_PASS_INPUTS {
                return Err(bad_bindings);
            }
            (groups.iter().all(|group| (1..=MAX_GROUPS).contains(group))
                && params.iter().all(|value| value.is_finite()))
            .then_some(())
            .ok_or(non_finite)
        }
        PassKind::Custom(spec) => {
            if !single_target || pass.reads.len() > MAX_PASS_INPUTS {
                return Err(bad_bindings);
            }
            if spec.name.is_empty() || spec.entry.is_empty() {
                return Err(bad_bindings);
            }
            (finite_rect(spec.bounds) && spec.params.iter().all(|value| value.is_finite()))
                .then_some(())
                .ok_or(non_finite)
        }
        PassKind::Copy { size, .. } => {
            let source_ok = matches!(
                pass.reads.as_slice(),
                [TextureRef::Surface] | [TextureRef::Transient(_)]
            );
            let dest_ok = matches!(pass.writes.as_slice(), [TextureRef::Transient(_)]);
            (source_ok && dest_ok && !size.is_empty())
                .then_some(())
                .ok_or(bad_bindings)
        }
    }
}

fn default_state(reference: TextureRef) -> ResourceState {
    match reference {
        TextureRef::Surface => ResourceState::Present,
        TextureRef::Persistent(_) => ResourceState::ShaderRead,
        TextureRef::Transient(_) => ResourceState::Undefined,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum SweepKind {
    Start = 0,
    End = 1,
}

#[derive(Clone, Copy, Debug)]
struct SweepEvent {
    pass: usize,
    kind: SweepKind,
    position: usize,
}

#[derive(Default, Clone, Copy)]
struct RangeSummary {
    active_end: u64,
    ended_end: u64,
}

#[derive(Default)]
struct HeapSweep {
    offsets: Vec<u64>,
    owners: Vec<usize>,
    ranges: Vec<RangeSummary>,
}

impl HeapSweep {
    fn prepare(&mut self) {
        if self.offsets.is_empty() {
            return;
        }
        self.offsets.sort_unstable();
        self.offsets.dedup();
        self.owners.resize(self.offsets.len(), 0);
        self.ranges.clear();
        self.ranges.resize(
            self.offsets.len().next_power_of_two() * 2,
            RangeSummary::default(),
        );
    }

    fn overlap(
        &self,
        start: u64,
        end: u64,
        maximum: impl Fn(RangeSummary) -> u64,
    ) -> Option<usize> {
        if maximum(self.ranges[1]) <= start {
            return None;
        }
        let base = self.ranges.len() / 2;
        let mut node = 1;
        while node < base {
            node *= 2;
            node += usize::from(maximum(self.ranges[node]) <= start);
        }
        let slot = node - base;
        (self.offsets[slot] < end).then_some(slot)
    }

    fn update(&mut self, start: u64, end: u64, event: SweepEvent) {
        let slot = self.offsets.binary_search(&start).unwrap();
        let mut node = self.ranges.len() / 2 + slot;
        let leaf = &mut self.ranges[node];
        match event.kind {
            SweepKind::Start => {
                self.owners[slot] = event.position;
                leaf.active_end = end;
            }
            SweepKind::End => {
                leaf.active_end = 0;
                leaf.ended_end = leaf.ended_end.max(end);
            }
        }
        while node > 1 {
            node /= 2;
            let left = self.ranges[node * 2];
            let right = self.ranges[node * 2 + 1];
            self.ranges[node] = RangeSummary {
                active_end: left.active_end.max(right.active_end),
                ended_end: left.ended_end.max(right.ended_end),
            };
        }
    }
}

#[derive(Default)]
struct ValidationScratch {
    texture_index: HashMap<TransientId, usize>,
    written: Vec<bool>,
    lifetimes: Vec<Option<Lifetime>>,
    events: Vec<SweepEvent>,
    heap: HeapSweep,
    aliases: HashSet<(usize, TransientId)>,
    states: HashMap<TextureRef, ResourceState>,
}

impl ValidationScratch {
    fn clear(&mut self) {
        self.texture_index.clear();
        self.written.clear();
        self.lifetimes.clear();
        self.events.clear();
        self.heap.offsets.clear();
        self.aliases.clear();
        self.states.clear();
    }
}

thread_local! {
    static SCRATCH: RefCell<ValidationScratch> = RefCell::new(ValidationScratch::default());
}

fn with_scratch<R>(f: impl FnOnce(&mut ValidationScratch) -> R) -> R {
    SCRATCH.with(|cell| match cell.try_borrow_mut() {
        Ok(mut scratch) => {
            scratch.clear();
            f(&mut scratch)
        }
        Err(_) => {
            let mut local = ValidationScratch::default();
            f(&mut local)
        }
    })
}

fn apply_barriers(
    barriers: &[Barrier],
    pass: usize,
    states: &mut HashMap<TextureRef, ResourceState>,
) -> Result<(), PlanError> {
    for barrier in barriers {
        match barrier {
            Barrier::Transition { resource, from, to } => {
                let current = states
                    .get(resource)
                    .copied()
                    .unwrap_or_else(|| default_state(*resource));
                if current != *from {
                    return Err(PlanError::BarrierMismatch { pass });
                }
                states.insert(*resource, *to);
            }
            Barrier::Alias { after, .. } => {
                states.insert(TextureRef::Transient(*after), ResourceState::Undefined);
            }
        }
    }
    Ok(())
}

fn check_states(
    plan: &FramePlan,
    states: &mut HashMap<TextureRef, ResourceState>,
) -> Result<(), PlanError> {
    for (index, pass) in plan.passes.iter().enumerate() {
        apply_barriers(&pass.barriers, index, states)?;
        let wanted = pass
            .reads
            .iter()
            .map(|read| (*read, pass.kind.read_state()))
            .chain(
                pass.writes
                    .iter()
                    .map(|write| (*write, pass.kind.write_state())),
            );
        for (reference, required) in wanted {
            let actual = states
                .get(&reference)
                .copied()
                .unwrap_or_else(|| default_state(reference));
            let satisfied = actual == required
                || (matches!(reference, TextureRef::Persistent(_))
                    && required == ResourceState::ShaderRead);
            if !satisfied {
                return Err(PlanError::MissingBarrier { pass: index });
            }
        }
    }
    let end = plan.passes.len();
    apply_barriers(&plan.final_barriers, end, states)?;
    let surface = states
        .get(&TextureRef::Surface)
        .copied()
        .unwrap_or_else(|| default_state(TextureRef::Surface));
    (surface == ResourceState::Present)
        .then_some(())
        .ok_or(PlanError::SurfaceNotPresented)
}

fn validate_with_scratch(
    plan: &FramePlan,
    scratch: &mut ValidationScratch,
) -> Result<(), PlanError> {
    for (position, texture) in plan.textures.iter().enumerate() {
        scratch.texture_index.entry(texture.id).or_insert(position);
    }
    scratch.written.resize(plan.textures.len(), false);
    scratch.lifetimes.resize(plan.textures.len(), None);

    for (index, pass) in plan.passes.iter().enumerate() {
        let all_known = pass
            .reads
            .iter()
            .chain(&pass.writes)
            .all(|reference| match reference {
                TextureRef::Surface | TextureRef::Persistent(_) => true,
                TextureRef::Transient(id) => scratch.texture_index.contains_key(id),
            });
        if !all_known {
            return Err(PlanError::UnknownTexture { pass: index });
        }
        let may_read_surface = matches!(
            pass.kind,
            PassKind::Copy { .. }
                | PassKind::Filter {
                    shader: ShaderId::BlurDown,
                    ..
                }
        );
        if pass.reads.contains(&TextureRef::Surface) && !may_read_surface {
            return Err(PlanError::SurfaceRead { pass: index });
        }
        if pass
            .writes
            .iter()
            .any(|write| matches!(write, TextureRef::Persistent(_)))
        {
            return Err(PlanError::PersistentWrite { pass: index });
        }
        if pass.reads.iter().any(|read| pass.writes.contains(read)) {
            return Err(PlanError::ReadWriteHazard { pass: index });
        }
        check_kind(plan, index)?;
        for barrier in &pass.barriers {
            if let Barrier::Alias { after, .. } = barrier {
                scratch.aliases.insert((index, *after));
            }
        }
        for read in pass.reads.iter().filter_map(transient_of) {
            let idx = scratch.texture_index[&read];
            if !scratch.written[idx] {
                return Err(PlanError::ReadBeforeWrite { pass: index });
            }
        }
        for write in pass.writes.iter().filter_map(transient_of) {
            let idx = scratch.texture_index[&write];
            if pass.load == LoadOp::Load && !scratch.written[idx] {
                return Err(PlanError::LoadOfUndefined { pass: index });
            }
        }
        for write in pass.writes.iter().filter_map(transient_of) {
            let idx = scratch.texture_index[&write];
            scratch.written[idx] = true;
        }
        for id in pass
            .reads
            .iter()
            .chain(&pass.writes)
            .filter_map(transient_of)
        {
            let idx = scratch.texture_index[&id];
            match &mut scratch.lifetimes[idx] {
                Some(life) => life.last = index,
                slot @ None => {
                    *slot = Some(Lifetime {
                        first: index,
                        last: index,
                    });
                }
            }
        }
    }

    let mut heap_end = 0;
    let mut first_misaligned = None;
    for (position, texture) in plan.textures.iter().enumerate() {
        let idx = scratch.texture_index[&texture.id];
        let Some(life) = scratch.lifetimes[idx] else {
            continue;
        };
        let bytes = texture.bytes();
        heap_end = heap_end.max(texture.heap_offset + bytes);
        if first_misaligned.is_none() && texture.heap_offset != align_up(texture.heap_offset, 256) {
            first_misaligned = Some(texture.id);
        }
        if bytes > 0 {
            scratch.heap.offsets.push(texture.heap_offset);
            scratch.events.push(SweepEvent {
                pass: life.first,
                kind: SweepKind::Start,
                position,
            });
            scratch.events.push(SweepEvent {
                pass: life.last,
                kind: SweepKind::End,
                position,
            });
        }
    }
    if plan.heap_bytes < heap_end {
        return Err(PlanError::HeapTooSmall);
    }
    if let Some(texture) = first_misaligned {
        return Err(PlanError::HeapMisaligned { texture });
    }

    scratch
        .events
        .sort_unstable_by_key(|event| (event.pass, event.kind, event.position));

    scratch.heap.prepare();
    let mut missing_alias: Option<(usize, TransientId)> = None;
    for &event in &scratch.events {
        let texture = &plan.textures[event.position];
        let start = texture.heap_offset;
        let end = start + texture.bytes();
        if event.kind == SweepKind::Start {
            if let Some(slot) = scratch.heap.overlap(start, end, |range| range.active_end) {
                let position = scratch.heap.owners[slot];
                let other = plan.textures[position].id;
                let (first, second) = if position < event.position {
                    (other, texture.id)
                } else {
                    (texture.id, other)
                };
                return Err(PlanError::AliasOverlap { first, second });
            }
            if missing_alias.is_none_or(|(prev_pos, _)| event.position < prev_pos)
                && scratch
                    .heap
                    .overlap(start, end, |range| range.ended_end)
                    .is_some()
                && !scratch.aliases.contains(&(event.pass, texture.id))
            {
                missing_alias = Some((event.position, texture.id));
            }
        }
        scratch.heap.update(start, end, event);
    }
    if let Some((_, texture)) = missing_alias {
        return Err(PlanError::MissingAliasBarrier { texture });
    }

    check_states(plan, &mut scratch.states)
}

pub fn validate(plan: &FramePlan) -> Result<(), PlanError> {
    with_scratch(|scratch| validate_with_scratch(plan, scratch))
}
