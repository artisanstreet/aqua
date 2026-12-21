use std::collections::{HashMap, HashSet};

use crate::{
    Extent, FramePlan, Pass, PassKind, TextureFormat, TextureHandle, TextureRef, ToneCurve,
    TransientId,
};

const MAX_TEXELS: u64 = 8 * 1024 * 1024;
const MAX_EXTRA_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PASSES: usize = 4096;
const MAX_INSTANCES: usize = 32_768;
const MAX_SHADER_BYTES: usize = 1 << 20;

struct Contents {
    extent: Extent,
    format: TextureFormat,
    tone: ToneCurve,
    passes: Vec<Pass>,
}

#[derive(Default)]
struct Stored {
    layers: HashMap<TransientId, Contents>,
    inputs: HashSet<TextureHandle>,
}

#[derive(Default)]
pub struct LayerCache {
    previous: Stored,
    shared: HashSet<TransientId>,
}

#[derive(Default)]
pub struct LayerFrame {
    next: Stored,
    reused: HashSet<TransientId>,
    skipped_passes: u32,
    skipped_instances: u32,
}

impl LayerFrame {
    pub fn reuses(&self, id: TransientId) -> bool {
        self.reused.contains(&id)
    }

    pub fn retains(&self, id: TransientId) -> bool {
        self.next.layers.contains_key(&id)
    }

    pub fn skips(&self, pass: &Pass) -> bool {
        matches!(pass.writes.as_slice(), [TextureRef::Transient(id)] if self.reuses(*id))
    }

    pub fn skipped_passes(&self) -> u32 {
        self.skipped_passes
    }

    pub fn skipped_instances(&self) -> u32 {
        self.skipped_instances
    }
}

impl LayerCache {
    pub fn separate_slots<T: Copy>(
        plan: &FramePlan,
        slots: &mut Vec<T>,
        slot_of: &mut [usize],
        available: u64,
        bytes: impl Fn(&T) -> u64,
    ) {
        if slots.len() == slot_of.len() || available == 0 {
            return;
        }
        let mut users = vec![0; slots.len()];
        for &slot in slot_of.iter() {
            users[slot] += 1;
        }
        let mut budget = available.min(MAX_EXTRA_BYTES);
        let candidates = Self::default().begin(plan);
        for (texture, slot) in plan.textures.iter().zip(slot_of) {
            if users[*slot] == 1 || !candidates.retains(texture.id) {
                continue;
            }
            let size = bytes(&slots[*slot]);
            if size <= budget {
                users[*slot] -= 1;
                budget -= size;
                slots.push(slots[*slot]);
                *slot = slots.len() - 1;
            }
        }
    }

    pub fn reassign(&mut self, slots: &HashMap<TransientId, usize>) {
        self.previous = Stored::default();
        self.shared.clear();
        let mut assigned = HashMap::with_capacity(slots.len());
        for (&id, &slot) in slots {
            if let Some(other) = assigned.insert(slot, id) {
                self.shared.extend([other, id]);
            }
        }
    }

    pub fn compatible(&self, plan: &FramePlan, slots: &HashMap<TransientId, usize>) -> bool {
        if self.shared.is_empty() {
            return true;
        }
        let lives = crate::analysis::lifetimes(&plan.passes);
        let mut assigned: Vec<_> = self
            .shared
            .iter()
            .map(|id| (slots[id], lives[id]))
            .collect();
        assigned.sort_unstable_by_key(|(slot, life)| (*slot, life.first));
        assigned
            .windows(2)
            .all(|pair| pair[0].0 != pair[1].0 || !pair[0].1.overlaps(pair[1].1))
    }

    pub fn invalidate(&mut self, handle: TextureHandle) {
        self.previous.inputs.remove(&handle);
    }

    pub fn begin(&mut self, plan: &FramePlan) -> LayerFrame {
        let mut previous = std::mem::take(&mut self.previous);
        let mut frame = LayerFrame::default();
        if plan.textures.is_empty() || plan.passes.len() > MAX_PASSES {
            return frame;
        }
        let mut available = MAX_TEXELS;
        let mut candidates = HashMap::with_capacity(plan.textures.len());
        for texture in &plan.textures {
            let pixels = texture.extent.texels();
            if !self.shared.contains(&texture.id) && pixels <= available {
                candidates.insert(texture.id, (texture, Vec::new()));
                available -= pixels;
            }
        }
        let mut seen = HashSet::new();
        let mut order = Vec::new();
        let mut instances = 0;
        let mut shader_bytes = 0;
        for pass in &plan.passes {
            for read in &pass.reads {
                if let TextureRef::Transient(id) = read
                    && seen.insert(*id)
                {
                    order.push(*id);
                }
            }
            let [TextureRef::Transient(id)] = pass.writes.as_slice() else {
                continue;
            };
            if seen.contains(id)
                || pass.reads.contains(&TextureRef::Surface)
                || matches!(pass.kind, PassKind::Compute { .. })
            {
                candidates.remove(id);
            } else if let Some((_, writers)) = candidates.get_mut(id) {
                instances += pass.kind.draw_count();
                if let PassKind::Custom(spec) = &pass.kind {
                    shader_bytes += spec.hlsl.len()
                        + spec.entry.len()
                        + spec.name.len()
                        + std::mem::size_of_val(spec.params.as_slice());
                }
                if instances > MAX_INSTANCES || shader_bytes > MAX_SHADER_BYTES {
                    return frame;
                }
                writers.push(pass);
            }
        }
        for id in order {
            let Some((texture, writers)) = candidates.remove(&id) else {
                continue;
            };
            let mut clean = true;
            let mut independent = true;
            for read in writers.iter().flat_map(|pass| &pass.reads) {
                match read {
                    TextureRef::Surface => unreachable!("invariant: surface reads excluded"),
                    TextureRef::Transient(source) => {
                        independent &= frame.retains(*source);
                        clean &= frame.reuses(*source);
                    }
                    TextureRef::Persistent(handle) => {
                        frame.next.inputs.insert(*handle);
                        clean &= previous.inputs.contains(handle);
                    }
                }
            }
            if !independent {
                continue;
            }
            let matches = previous.layers.remove(&id).filter(|entry| {
                entry.extent == texture.extent
                    && entry.format == texture.format
                    && entry.tone == plan.text_tone
                    && entry.passes.iter().eq(writers.iter().copied())
            });
            let contents = match matches {
                Some(entry) => {
                    if clean {
                        frame.reused.insert(id);
                        frame.skipped_passes += writers.len() as u32;
                        frame.skipped_instances += writers
                            .iter()
                            .map(|pass| pass.kind.draw_count() as u32)
                            .sum::<u32>();
                    }
                    entry
                }
                None => Contents {
                    extent: texture.extent,
                    format: texture.format,
                    tone: plan.text_tone,
                    passes: writers.into_iter().cloned().collect(),
                },
            };
            frame.next.layers.insert(id, contents);
        }
        frame
    }

    pub fn finish(&mut self, frame: LayerFrame) {
        self.previous = frame.next;
    }
}
