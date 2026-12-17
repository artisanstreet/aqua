use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};

use aqua_core::{geometry::Rect, Oklch};

use crate::analysis::{
    align_up, first_writers, independent, intersect, lifetimes, union, Lifetime,
};
use crate::plan::{
    Barrier, Coverage, Extent, FramePlan, GlyphInstance, LoadOp, Pass, PassKind, QuadInstance,
    ResourceState, ShaderId, ShadowInstance, TextureFormat, TextureHandle, TextureRef, TransientId,
    TransientTexture,
};
use crate::slug::SlugInstance;
use crate::tone::ToneCurve;
use crate::validate::{validate, PlanError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlanLimits {
    pub heap_alignment: u64,
    pub max_texture_extent: u32,
    pub bindless: bool,
}

impl Default for PlanLimits {
    fn default() -> Self {
        Self {
            heap_alignment: 64 * 1024,
            max_texture_extent: 16384,
            bindless: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceDesc {
    pub extent: Extent,
    pub format: TextureFormat,
}

#[derive(Clone, Debug)]
pub struct RenderGraph {
    pub extent: Extent,
    pub clear: Oklch,
    resources: Vec<ResourceDesc>,
    passes: Vec<Pass>,
    extents: Vec<Option<Rect>>,
    pass_index: PassIndex,
    touched: HashMap<TextureRef, Vec<usize>>,
    merged: usize,
    slug_scratch: Vec<SlugInstance>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlanStats {
    pub culled_passes: usize,
    pub culled_instances: usize,
    pub merged_passes: usize,
    pub aliased_bytes_saved: u64,
}

impl RenderGraph {
    pub fn new(extent: Extent, clear: Oklch) -> Self {
        Self {
            extent,
            clear,
            resources: Vec::new(),
            passes: Vec::new(),
            extents: Vec::new(),
            pass_index: PassIndex::default(),
            touched: HashMap::new(),
            merged: 0,
            slug_scratch: Vec::new(),
        }
    }

    pub fn create(&mut self, extent: Extent, format: TextureFormat) -> TextureRef {
        let id = TransientId(self.resources.len() as u32);
        self.resources.push(ResourceDesc { extent, format });
        TextureRef::Transient(id)
    }

    pub fn push(&mut self, pass: Pass) {
        match batchable(&pass) {
            true => {
                let before = self.passes.len();
                let merged = place(
                    &mut self.passes,
                    &mut self.extents,
                    &mut self.pass_index,
                    pass,
                );
                self.merged += usize::from(merged);
                if self.passes.len() > before {
                    record_touched(&mut self.touched, before, &self.passes[before]);
                }
            }
            false => {
                let index = self.passes.len();
                self.extents.push(drawn_extent(&pass));
                self.pass_index.record(index, &pass);
                record_touched(&mut self.touched, index, &pass);
                self.passes.push(pass);
            }
        }
    }

    pub fn draw_quad(&mut self, target: TextureRef, quad: QuadInstance) {
        let extent = clip_to(quad.covered(), quad.clip);
        let tag = Tag::Quad;
        let found = self.find_batch(target, tag, extent);
        match (found, &mut self.passes) {
            (Some(index), passes) => {
                if let PassKind::Instanced { instances, .. } = &mut passes[index].kind {
                    instances.push(quad);
                }
                self.merged += 1;
                self.extents[index] = grown(self.extents[index], extent);
            }
            _ => self.start_batch(
                PassKind::Instanced {
                    shader: ShaderId::Quad,
                    instances: vec![quad],
                },
                Vec::new(),
                target,
                extent,
            ),
        }
    }

    pub fn draw_shadow(&mut self, target: TextureRef, shadow: ShadowInstance) {
        let extent = clip_to(shadow.covered(), shadow.clip);
        let found = self.find_batch(target, Tag::Shadow, extent);
        match found {
            Some(index) => {
                if let PassKind::Shadows { instances } = &mut self.passes[index].kind {
                    instances.push(shadow);
                }
                self.merged += 1;
                self.extents[index] = grown(self.extents[index], extent);
            }
            None => self.start_batch(
                PassKind::Shadows {
                    instances: vec![shadow],
                },
                Vec::new(),
                target,
                extent,
            ),
        }
    }

    pub fn draw_glyphs(
        &mut self,
        target: TextureRef,
        atlas: TextureHandle,
        glyphs: impl Iterator<Item = GlyphInstance> + Clone,
    ) {
        self.draw_coverage(target, atlas, glyphs, Coverage::Text, None);
    }

    pub fn draw_coverage(
        &mut self,
        target: TextureRef,
        atlas: TextureHandle,
        glyphs: impl Iterator<Item = GlyphInstance> + Clone,
        coverage: Coverage,
        ink: Option<crate::TextInk>,
    ) {
        let extent = fold_extent(glyphs.clone().map(|g| clip_to(g.bounds, g.clip))).flatten();
        let found = self.find_batch(target, Tag::Glyphs(atlas, coverage, ink), extent);
        match found {
            Some(index) => {
                if let PassKind::Glyphs { instances, .. } = &mut self.passes[index].kind {
                    instances.extend(glyphs);
                }
                self.merged += 1;
                self.extents[index] = grown(self.extents[index], extent);
            }
            None => self.start_batch(
                PassKind::Glyphs {
                    ink,
                    atlas,
                    coverage,
                    instances: glyphs.collect(),
                },
                vec![TextureRef::Persistent(atlas)],
                target,
                extent,
            ),
        }
    }

    pub fn draw_slug(
        &mut self,
        target: TextureRef,
        store: TextureHandle,
        ink: Option<crate::TextInk>,
        shimmer: Option<crate::slug::SlugShimmer>,
        glyphs: impl Iterator<Item = SlugInstance>,
    ) {
        let mut scratch = std::mem::take(&mut self.slug_scratch);
        scratch.clear();
        scratch.extend(glyphs);
        let extent = fold_extent(scratch.iter().map(|g| clip_to(g.covered(), g.clip))).flatten();
        let found = self.find_batch(target, Tag::Slug(store, shimmer, ink), extent);
        match found {
            Some(index) => {
                if let PassKind::Slug { instances, .. } = &mut self.passes[index].kind {
                    instances.extend_from_slice(&scratch);
                }
                self.merged += 1;
                self.extents[index] = grown(self.extents[index], extent);
            }
            None => self.start_batch(
                PassKind::Slug {
                    ink,
                    store,
                    instances: scratch.clone(),
                    shimmer,
                },
                vec![TextureRef::Persistent(store)],
                target,
                extent,
            ),
        }
        self.slug_scratch = scratch;
    }

    fn start_batch(
        &mut self,
        kind: PassKind,
        reads: Vec<TextureRef>,
        target: TextureRef,
        extent: Option<Rect>,
    ) {
        let index = self.passes.len();
        let pass = Pass::new(kind, reads, vec![target]);
        self.pass_index.record(index, &pass);
        record_touched(&mut self.touched, index, &pass);
        self.passes.push(pass);
        self.extents.push(extent);
    }

    fn find_batch(&self, target: TextureRef, tag: Tag, extent: Option<Rect>) -> Option<usize> {
        let indices = self.touched.get(&target)?;
        for &index in indices.iter().rev() {
            let earlier = &self.passes[index];
            let same_target = earlier.writes.as_slice() == [target];
            if same_target
                && earlier.load == LoadOp::Load
                && earlier.constants.is_empty()
                && tag.matches(&earlier.kind)
            {
                return Some(index);
            }
            let disjoint = same_target
                && !earlier.reads.contains(&target)
                && matches!((self.extents[index], extent), (Some(a), Some(b)) if intersect(a, b).is_none());
            if !disjoint {
                return None;
            }
        }
        None
    }

    pub fn passes(&self) -> &[Pass] {
        &self.passes
    }

    pub(crate) fn has_writer(&self, target: TextureRef) -> bool {
        self.pass_index.last_writer.contains_key(&target)
    }

    pub fn extent_of(&self, reference: TextureRef) -> Option<Extent> {
        match reference {
            TextureRef::Surface => Some(self.extent),
            TextureRef::Transient(id) => self.resources.get(id.0 as usize).map(|r| r.extent),
            TextureRef::Persistent(_) => None,
        }
    }

    pub fn plan(self, limits: PlanLimits) -> Result<FramePlan, PlanError> {
        self.plan_with_stats(limits).map(|(plan, _)| plan)
    }

    pub fn plan_with_stats(
        mut self,
        limits: PlanLimits,
    ) -> Result<(FramePlan, PlanStats), PlanError> {
        let mut stats = PlanStats::default();
        self.check_resources(limits)?;
        let mut passes = std::mem::take(&mut self.passes);
        stats.culled_instances = cull_instances(&self, &mut passes);
        passes = drop_unfed(passes);
        let before = passes.len();
        passes = cull_passes(passes);
        stats.culled_passes = before - passes.len();
        let before = passes.len();
        passes = merge_passes(passes);
        stats.merged_passes = before - passes.len() + self.merged;
        ensure_surface_clear(&mut passes, self.clear);
        let lives = lifetimes(&passes);
        let (textures, heap_bytes, naive) = allocate(&self, &lives, limits.heap_alignment);
        stats.aliased_bytes_saved = naive.saturating_sub(heap_bytes);
        assign_loads(&mut passes, self.clear);
        let final_barriers = derive_barriers(&mut passes, &textures, &lives);
        let plan = FramePlan {
            extent: self.extent,
            clear: self.clear,
            textures,
            passes,
            heap_bytes,
            final_barriers,
            text_tone: ToneCurve::default(),
        };
        validate(&plan)?;
        Ok((plan, stats))
    }

    fn check_resources(&self, limits: PlanLimits) -> Result<(), PlanError> {
        self.resources
            .iter()
            .enumerate()
            .find(|(_, desc)| {
                desc.extent.width > limits.max_texture_extent
                    || desc.extent.height > limits.max_texture_extent
            })
            .map_or(Ok(()), |(index, _)| {
                Err(PlanError::TextureTooLarge {
                    texture: TransientId(index as u32),
                })
            })
    }
}

fn target_extent(graph: &RenderGraph, pass: &Pass) -> Extent {
    pass.writes
        .first()
        .and_then(|target| graph.extent_of(*target))
        .unwrap_or(graph.extent)
}

fn visible(
    bounds: aqua_core::geometry::Rect,
    clip: Option<aqua_core::geometry::Rect>,
    target: Extent,
) -> bool {
    let inside = intersect(bounds, target.bounds());
    match (inside, clip) {
        (None, _) => false,
        (Some(area), Some(clip)) => intersect(area, clip).is_some(),
        (Some(_), None) => true,
    }
}

fn cull_instances(graph: &RenderGraph, passes: &mut Vec<Pass>) -> usize {
    let mut culled = 0;
    for pass in passes.iter_mut() {
        let target = target_extent(graph, pass);
        let before = pass.kind.draw_count();
        match &mut pass.kind {
            PassKind::Solids { .. } | PassKind::SrgbaSolids { .. } => {}
            PassKind::Instanced { instances, .. } => instances.retain(|quad| {
                let paints = quad.opacity > 0.0
                    && (quad.fill.alpha > 0.0
                        || quad.gradient.is_some()
                        || (quad.border_width > 0.0 && quad.border_color.alpha > 0.0));
                paints && visible(quad.covered(), quad.clip, target)
            }),
            PassKind::Shadows { instances } => instances.retain(|shadow| {
                shadow.opacity > 0.0
                    && shadow.color.alpha > 0.0
                    && visible(shadow.covered(), shadow.clip, target)
            }),
            PassKind::Glyphs { instances, .. } => instances.retain(|glyph| {
                glyph.opacity > 0.0
                    && glyph.color.alpha > 0.0
                    && visible(glyph.bounds, glyph.clip, target)
            }),
            PassKind::Images { instances } => {
                instances.retain(|image| {
                    image.opacity > 0.0 && visible(image.covered(), image.clip, target)
                });
                pass.reads
                    .retain(|read| instances.iter().any(|image| image.reads(*read)));
            }
            PassKind::Slug { instances, .. } => instances.retain(|glyph| {
                glyph.opacity > 0.0
                    && glyph.color.alpha > 0.0
                    && visible(glyph.covered(), glyph.clip, target)
            }),
            PassKind::Fullscreen { .. }
            | PassKind::Filter { .. }
            | PassKind::Compute { .. }
            | PassKind::Copy { .. }
            | PassKind::Custom(_) => {}
        }
        culled += before - pass.kind.draw_count();
    }
    passes.retain(|pass| {
        let drawing = matches!(
            pass.kind,
            PassKind::Instanced { .. }
                | PassKind::Shadows { .. }
                | PassKind::Glyphs { .. }
                | PassKind::Images { .. }
                | PassKind::Slug { .. }
        );
        !drawing || pass.kind.draw_count() > 0
    });
    culled
}

fn drop_unfed(passes: Vec<Pass>) -> Vec<Pass> {
    let mut written: HashSet<TextureRef> = HashSet::new();
    passes
        .into_iter()
        .filter(|pass| {
            let fed = pass
                .reads
                .iter()
                .all(|read| !matches!(read, TextureRef::Transient(_)) || written.contains(read));
            if fed {
                written.extend(pass.writes.iter().copied());
            }
            fed
        })
        .collect()
}

fn cull_passes(passes: Vec<Pass>) -> Vec<Pass> {
    let mut live: HashSet<TextureRef> = HashSet::from([TextureRef::Surface]);
    let mut keep = vec![false; passes.len()];
    for (index, pass) in passes.iter().enumerate().rev() {
        if pass.writes.iter().any(|write| live.contains(write)) {
            keep[index] = true;
            live.extend(pass.reads.iter().copied());
            live.extend(pass.writes.iter().copied());
        }
    }
    passes
        .into_iter()
        .zip(keep)
        .filter_map(|(pass, keep)| keep.then_some(pass))
        .collect()
}

fn same_batch(a: &Pass, b: &Pass) -> bool {
    a.writes == b.writes && a.load == b.load && a.constants == b.constants && {
        match (&a.kind, &b.kind) {
            (PassKind::Instanced { shader: x, .. }, PassKind::Instanced { shader: y, .. }) => {
                x == y
            }
            (PassKind::Shadows { .. }, PassKind::Shadows { .. }) => true,
            (
                PassKind::Glyphs {
                    atlas: x,
                    ink: ink_x,
                    coverage: a,
                    ..
                },
                PassKind::Glyphs {
                    atlas: y,
                    ink: ink_y,
                    coverage: b,
                    ..
                },
            ) => x == y && a == b && ink_x == ink_y,
            (PassKind::Images { .. }, PassKind::Images { .. }) => true,
            (
                PassKind::Slug {
                    store: x,
                    ink: ink_x,
                    shimmer: sx,
                    ..
                },
                PassKind::Slug {
                    store: y,
                    ink: ink_y,
                    shimmer: sy,
                    ..
                },
            ) => x == y && sx == sy && ink_x == ink_y,
            _ => false,
        }
    }
}

fn absorb(target: &mut Pass, source: Pass) {
    match (&mut target.kind, source.kind) {
        (
            PassKind::Instanced { instances, .. },
            PassKind::Instanced {
                instances: more, ..
            },
        ) => instances.extend(more),
        (PassKind::Shadows { instances }, PassKind::Shadows { instances: more }) => {
            instances.extend(more)
        }
        (
            PassKind::Glyphs { instances, .. },
            PassKind::Glyphs {
                instances: more, ..
            },
        ) => instances.extend(more),
        (
            PassKind::Slug { instances, .. },
            PassKind::Slug {
                instances: more, ..
            },
        ) => instances.extend(more),
        (PassKind::Images { instances }, PassKind::Images { instances: more }) => {
            instances.extend(more);
            source.reads.into_iter().for_each(|read| {
                if !target.reads.contains(&read) {
                    target.reads.push(read);
                }
            });
        }
        _ => {}
    }
}

#[derive(Clone, Copy)]
enum Tag {
    Quad,
    Shadow,
    Glyphs(TextureHandle, Coverage, Option<crate::TextInk>),
    Slug(
        TextureHandle,
        Option<crate::slug::SlugShimmer>,
        Option<crate::TextInk>,
    ),
}

impl Tag {
    fn matches(self, kind: &PassKind) -> bool {
        match (self, kind) {
            (
                Tag::Quad,
                PassKind::Instanced {
                    shader: ShaderId::Quad,
                    ..
                },
            ) => true,
            (Tag::Shadow, PassKind::Shadows { .. }) => true,
            (
                Tag::Glyphs(a, tone, ink),
                PassKind::Glyphs {
                    atlas,
                    coverage,
                    ink: other,
                    ..
                },
            ) => a == *atlas && tone == *coverage && ink == *other,
            (
                Tag::Slug(a, sa, ink),
                PassKind::Slug {
                    store,
                    shimmer,
                    ink: other,
                    ..
                },
            ) => a == *store && sa == *shimmer && ink == *other,
            _ => false,
        }
    }
}

fn clip_to(covered: Rect, clip: Option<Rect>) -> Option<Rect> {
    match clip {
        Some(clip) => intersect(covered, clip),
        None => Some(covered),
    }
}

fn fold_extent(rects: impl Iterator<Item = Option<Rect>>) -> Option<Option<Rect>> {
    rects.into_iter().try_fold(None::<Rect>, |acc, rect| {
        rect.map(|rect| Some(acc.map_or(rect, |acc| union(acc, rect))))
    })
}

fn drawn_extent(pass: &Pass) -> Option<Rect> {
    let clipped = |covered: Rect, clip: Option<Rect>| match clip {
        Some(clip) => intersect(covered, clip),
        None => Some(covered),
    };
    let extent = match &pass.kind {
        PassKind::Instanced { instances, .. } => {
            fold_extent(instances.iter().map(|q| clipped(q.covered(), q.clip)))
        }
        PassKind::Shadows { instances } => {
            fold_extent(instances.iter().map(|s| clipped(s.covered(), s.clip)))
        }
        PassKind::Glyphs { instances, .. } => {
            fold_extent(instances.iter().map(|g| clipped(g.bounds, g.clip)))
        }
        PassKind::Images { instances } => {
            fold_extent(instances.iter().map(|i| clipped(i.covered(), i.clip)))
        }
        PassKind::Slug { instances, .. } => {
            fold_extent(instances.iter().map(|g| clipped(g.covered(), g.clip)))
        }
        _ => None,
    };
    extent.flatten()
}

fn spatially_disjoint(
    earlier: &Pass,
    earlier_extent: Option<Rect>,
    pass: &Pass,
    extent: Option<Rect>,
) -> bool {
    let (Some(a), Some(b)) = (earlier_extent, extent) else {
        return false;
    };
    earlier.writes == pass.writes
        && earlier.writes.len() == 1
        && !earlier.reads.contains(&earlier.writes[0])
        && !pass.reads.contains(&pass.writes[0])
        && intersect(a, b).is_none()
}

fn batchable(pass: &Pass) -> bool {
    matches!(
        pass.kind,
        PassKind::Instanced { .. }
            | PassKind::Shadows { .. }
            | PassKind::Glyphs { .. }
            | PassKind::Slug { .. }
    ) && pass
        .reads
        .iter()
        .all(|read| !matches!(read, TextureRef::Transient(_)))
}

fn grown(existing: Option<Rect>, added: Option<Rect>) -> Option<Rect> {
    match (existing, added) {
        (Some(a), Some(b)) => Some(union(a, b)),
        _ => None,
    }
}

#[derive(Clone, Debug, Default)]
struct PassIndex {
    last_writer: HashMap<TextureRef, usize>,
    last_reader: HashMap<TextureRef, usize>,
    writers_of: HashMap<TextureRef, Vec<usize>>,
}

impl PassIndex {
    fn record(&mut self, index: usize, pass: &Pass) {
        for &write in &pass.writes {
            self.last_writer.insert(write, index);
            let writers = self.writers_of.entry(write).or_default();
            if writers.last() != Some(&index) {
                writers.push(index);
            }
        }
        for &read in &pass.reads {
            self.last_reader.insert(read, index);
        }
    }

    fn record_absorbed_reads(&mut self, index: usize, reads: &[TextureRef]) {
        for &read in reads {
            self.last_reader
                .entry(read)
                .and_modify(|last| *last = (*last).max(index))
                .or_insert(index);
        }
    }
}

fn record_touched(touched: &mut HashMap<TextureRef, Vec<usize>>, index: usize, pass: &Pass) {
    for &tex in pass.writes.iter().chain(&pass.reads) {
        let list = touched.entry(tex).or_default();
        if list.last() != Some(&index) {
            list.push(index);
        }
    }
}

fn mergeable_kind(kind: &PassKind) -> bool {
    matches!(
        kind,
        PassKind::Instanced { .. }
            | PassKind::Shadows { .. }
            | PassKind::Glyphs { .. }
            | PassKind::Images { .. }
            | PassKind::Slug { .. }
    )
}

fn merge_target(
    result: &[Pass],
    extents: &[Option<Rect>],
    index: &PassIndex,
    pass: &Pass,
    extent: Option<Rect>,
) -> Option<usize> {
    if !mergeable_kind(&pass.kind) {
        return None;
    }
    let [target] = pass.writes.as_slice() else {
        for (i, earlier) in result.iter().enumerate().rev() {
            if same_batch(earlier, pass) {
                return Some(i);
            }
            if !independent(earlier, pass) && !spatially_disjoint(earlier, extents[i], pass, extent)
            {
                return None;
            }
        }
        return None;
    };

    let mut min_index = 0usize;
    for &read in &pass.reads {
        if read != *target
            && let Some(&writer) = index.last_writer.get(&read)
        {
            min_index = min_index.max(writer + 1);
        }
    }
    if let Some(&reader) = index.last_reader.get(target) {
        let bound = if result[reader].writes.as_slice() == [*target] {
            reader
        } else {
            reader + 1
        };
        min_index = min_index.max(bound);
    }

    let writers = index.writers_of.get(target)?;
    for &i in writers.iter().rev() {
        if i < min_index {
            break;
        }
        let earlier = &result[i];
        if same_batch(earlier, pass) {
            return Some(i);
        }
        if !independent(earlier, pass) && !spatially_disjoint(earlier, extents[i], pass, extent) {
            return None;
        }
    }
    None
}

fn place(
    passes: &mut Vec<Pass>,
    extents: &mut Vec<Option<Rect>>,
    pass_index: &mut PassIndex,
    pass: Pass,
) -> bool {
    let extent = drawn_extent(&pass);
    match merge_target(passes, extents, pass_index, &pass, extent) {
        Some(index) => {
            extents[index] = grown(extents[index], extent);
            if matches!(pass.kind, PassKind::Images { .. }) {
                pass_index.record_absorbed_reads(index, &pass.reads);
            }
            absorb(&mut passes[index], pass);
            true
        }
        None => {
            let index = passes.len();
            pass_index.record(index, &pass);
            passes.push(pass);
            extents.push(extent);
            false
        }
    }
}

fn merge_passes(passes: Vec<Pass>) -> Vec<Pass> {
    let mut result = Vec::with_capacity(passes.len());
    let mut extents = Vec::with_capacity(passes.len());
    let mut pass_index = PassIndex::default();
    passes.into_iter().for_each(|pass| {
        place(&mut result, &mut extents, &mut pass_index, pass);
    });
    result
}

fn allocate(
    graph: &RenderGraph,
    lives: &HashMap<TransientId, Lifetime>,
    alignment: u64,
) -> (Vec<TransientTexture>, u64, u64) {
    let mut order: Vec<(TransientId, Lifetime)> = lives.iter().map(|(id, l)| (*id, *l)).collect();
    order.sort_by_key(|(id, life)| (life.first, id.0));

    let mut active: BinaryHeap<Reverse<(usize, u64, u64)>> = BinaryHeap::new();
    let mut free: BTreeMap<u64, u64> = BTreeMap::new();
    let mut free_by_len: BTreeMap<(u64, u64), ()> = BTreeMap::new();
    let mut heap_end: u64 = 0;
    let mut max_heap: u64 = 0;
    let mut textures = Vec::with_capacity(order.len());
    let mut naive: u64 = 0;

    for (id, life) in order {
        while let Some(&Reverse((last, offset, size))) = active.peek() {
            if last >= life.first {
                break;
            }
            active.pop();
            let mut start = offset;
            let mut end = offset + size;
            if let Some((&prev_start, &prev_end)) = free.range(..=start).next_back()
                && prev_end == start
            {
                free.remove(&prev_start);
                free_by_len.remove(&(prev_end - prev_start, prev_start));
                start = prev_start;
            }
            if let Some(next_end) = free.remove(&end) {
                free_by_len.remove(&(next_end - end, end));
                end = next_end;
            }
            if end == heap_end {
                heap_end = start;
            } else {
                free.insert(start, end);
                free_by_len.insert((end - start, start), ());
            }
        }

        let desc = graph.resources[id.0 as usize];
        let size = align_up(
            desc.extent.texels() * desc.format.bytes_per_texel(),
            alignment,
        );
        naive += size;

        let candidate = if size == 0 {
            0
        } else {
            let max_free = free_by_len.keys().next_back().map_or(0, |&(len, _)| len);
            let chosen = if max_free >= size {
                free.iter()
                    .find(|&(&start, &end)| end - start >= size)
                    .map(|(&start, &end)| (start, end))
            } else {
                None
            };
            match chosen {
                Some((start, end)) => {
                    free.remove(&start);
                    free_by_len.remove(&(end - start, start));
                    let remainder_start = start + size;
                    if remainder_start < end {
                        free.insert(remainder_start, end);
                        free_by_len.insert((end - remainder_start, remainder_start), ());
                    }
                    start
                }
                None => {
                    let start = heap_end;
                    heap_end += size;
                    start
                }
            }
        };

        if size > 0 {
            max_heap = max_heap.max(candidate + size);
            active.push(Reverse((life.last, candidate, size)));
        }

        textures.push(TransientTexture {
            id,
            extent: desc.extent,
            format: desc.format,
            heap_offset: candidate,
        });
    }
    textures.sort_by_key(|texture| texture.id);
    (textures, max_heap, naive)
}

fn ensure_surface_clear(passes: &mut Vec<Pass>, clear: Oklch) {
    let first_write = passes
        .iter()
        .position(|pass| pass.writes.contains(&TextureRef::Surface));
    let first_read = passes
        .iter()
        .position(|pass| pass.reads.contains(&TextureRef::Surface));
    let uncleared = match (first_write, first_read) {
        (None, _) => true,
        (Some(write), Some(read)) => read < write,
        (Some(_), None) => false,
    };
    if uncleared {
        passes.insert(0, Pass::clear(TextureRef::Surface, clear));
    }
}

fn assign_loads(passes: &mut [Pass], clear: Oklch) {
    let first = first_writers(passes);
    for (index, pass) in passes.iter_mut().enumerate() {
        let Some(target) = pass.writes.first().copied() else {
            continue;
        };
        if first.get(&target) != Some(&index) {
            continue;
        }
        pass.load = match (target, &pass.kind) {
            (TextureRef::Surface, _) => LoadOp::Clear(clear),
            (_, PassKind::Copy { .. } | PassKind::Filter { .. } | PassKind::Compute { .. }) => {
                LoadOp::DontCare
            }
            _ => LoadOp::Clear(Oklch::TRANSPARENT),
        };
    }
}

fn derive_barriers(
    passes: &mut [Pass],
    textures: &[TransientTexture],
    lives: &HashMap<TransientId, Lifetime>,
) -> Vec<Barrier> {
    let mut state: HashMap<TextureRef, ResourceState> = HashMap::new();
    state.insert(TextureRef::Surface, ResourceState::Present);
    let mut starting: Vec<Vec<&TransientTexture>> = vec![Vec::new(); passes.len()];
    let mut ending: Vec<Vec<(usize, &TransientTexture)>> = vec![Vec::new(); passes.len()];
    for (order, texture) in textures.iter().enumerate() {
        if let Some(life) = lives.get(&texture.id) {
            if let Some(slot) = starting.get_mut(life.first) {
                slot.push(texture);
            }
            if let Some(slot) = ending.get_mut(life.last) {
                slot.push((order, texture));
            }
        }
    }
    let mut retired: BTreeMap<u64, (u64, TransientId, usize, usize)> = BTreeMap::new();
    let mut to_remove: Vec<u64> = Vec::new();
    for (index, pass) in passes.iter_mut().enumerate() {
        let mut barriers = Vec::new();
        for texture in starting[index].iter().copied() {
            let bytes = texture.bytes();
            if bytes == 0 {
                continue;
            }
            let start = texture.heap_offset;
            let end = start + bytes;
            let mut best: Option<(usize, usize, TransientId)> = None;
            if let Some((_, &(seg_end, seg_id, seg_last, seg_order))) =
                retired.range(..start).next_back()
                && seg_end > start
            {
                best = Some((seg_last, seg_order, seg_id));
            }
            for (_, &(_, seg_id, seg_last, seg_order)) in retired.range(start..end) {
                let candidate = (seg_last, seg_order, seg_id);
                if best.is_none_or(|prev| (candidate.0, candidate.1) > (prev.0, prev.1)) {
                    best = Some(candidate);
                }
            }
            if let Some((_, _, before)) = best {
                barriers.push(Barrier::Alias {
                    before,
                    after: texture.id,
                });
                state.insert(TextureRef::Transient(texture.id), ResourceState::Undefined);
            }
        }
        let wanted: Vec<(TextureRef, ResourceState)> = pass
            .reads
            .iter()
            .filter(|read| !matches!(read, TextureRef::Persistent(_)))
            .map(|read| (*read, pass.kind.read_state()))
            .chain(
                pass.writes
                    .iter()
                    .map(|write| (*write, pass.kind.write_state())),
            )
            .collect();
        for (resource, to) in wanted {
            let from = state
                .get(&resource)
                .copied()
                .unwrap_or(ResourceState::Undefined);
            if from != to {
                barriers.push(Barrier::Transition { resource, from, to });
                state.insert(resource, to);
            }
        }
        pass.barriers = barriers;

        for &(order, texture) in &ending[index] {
            let bytes = texture.bytes();
            if bytes == 0 {
                continue;
            }
            let start = texture.heap_offset;
            let end = start + bytes;
            let mut left_piece = None;
            let mut right_piece = None;
            to_remove.clear();
            if let Some((&seg_start, &(seg_end, seg_id, seg_last, seg_order))) =
                retired.range(..start).next_back()
                && seg_end > start
            {
                to_remove.push(seg_start);
                left_piece = Some((seg_start, (start, seg_id, seg_last, seg_order)));
                if seg_end > end {
                    right_piece = Some((end, (seg_end, seg_id, seg_last, seg_order)));
                }
            }
            for (&seg_start, &(seg_end, seg_id, seg_last, seg_order)) in retired.range(start..end) {
                to_remove.push(seg_start);
                if seg_end > end {
                    right_piece = Some((end, (seg_end, seg_id, seg_last, seg_order)));
                }
            }
            for key in to_remove.drain(..) {
                retired.remove(&key);
            }
            if let Some((k, v)) = left_piece {
                retired.insert(k, v);
            }
            retired.insert(start, (end, texture.id, index, order));
            if let Some((k, v)) = right_piece {
                retired.insert(k, v);
            }
        }
    }
    let surface = state
        .get(&TextureRef::Surface)
        .copied()
        .unwrap_or(ResourceState::Present);
    match surface {
        ResourceState::Present => Vec::new(),
        from => vec![Barrier::Transition {
            resource: TextureRef::Surface,
            from,
            to: ResourceState::Present,
        }],
    }
}
