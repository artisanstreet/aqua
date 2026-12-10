use aqua_graph::{FramePlan, Hasher128, PassKind};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Fingerprint {
    tag: u8,
    len: usize,
    hash: aqua_graph::Fingerprint,
}

fn finish(hasher: Hasher128, tag: u8, len: usize) -> Fingerprint {
    Fingerprint {
        tag,
        len,
        hash: hasher.finish(),
    }
}

fn fingerprint(kind: &PassKind) -> Fingerprint {
    let mut hasher = Hasher128::default();
    match kind {
        PassKind::Instanced { instances, .. } => {
            for quad in instances {
                hasher.write_rect(quad.bounds);
                hasher.write_f32(quad.radius);
                hasher.write_f32(quad.border_width);
                hasher.write_oklch(quad.fill);
                hasher.write_oklch(quad.border_color);
                hasher.write_opt_rect(quad.clip);
                hasher.write_f32(quad.opacity);
                hasher.write_linear(quad.linear);
                match &quad.gradient {
                    Some(grad) => {
                        hasher.write_u32(1);
                        hasher.write_f32(grad.start[0]);
                        hasher.write_f32(grad.start[1]);
                        hasher.write_f32(grad.end[0]);
                        hasher.write_f32(grad.end[1]);
                        for stop in &grad.stops {
                            hasher.write_f32(stop.offset);
                            hasher.write_oklch(stop.color);
                        }
                    }
                    None => hasher.write_u32(0),
                }
            }
            finish(hasher, 1, instances.len())
        }
        PassKind::Shadows { instances } => {
            for shadow in instances {
                hasher.write_rect(shadow.bounds);
                hasher.write_f32(shadow.radius);
                hasher.write_f32(shadow.offset[0]);
                hasher.write_f32(shadow.offset[1]);
                hasher.write_f32(shadow.sigma);
                hasher.write_f32(shadow.spread);
                hasher.write_oklch(shadow.color);
                hasher.write_opt_rect(shadow.clip);
                hasher.write_f32(shadow.opacity);
                hasher.write_u32(shadow.cast as u32);
            }
            finish(hasher, 2, instances.len())
        }
        PassKind::Glyphs { instances, .. } => {
            for glyph in instances {
                hasher.write_rect(glyph.bounds);
                hasher.write_rect(glyph.texels);
                hasher.write_oklch(glyph.color);
                hasher.write_opt_rect(glyph.clip);
                hasher.write_f32(glyph.opacity);
            }
            finish(hasher, 3, instances.len())
        }
        PassKind::Images { instances } => {
            for image in instances {
                hasher.write_rect(image.bounds);
                hasher.write_rect(image.texels);
                hasher.write_f32(image.radius);
                hasher.write_f32(image.opacity);
                hasher.write_opt_rect(image.clip);
                hasher.write_f32(image.clip_radius);
                hasher.write_u32(image.blend as u32);
                hasher.write_linear(image.linear);
                match image.mask {
                    Some(mask) => {
                        hasher.write_u32(1);
                        hasher.write_f32(mask.offset[0]);
                        hasher.write_f32(mask.offset[1]);
                        hasher.write_f32(mask.scale[0]);
                        hasher.write_f32(mask.scale[1]);
                    }
                    None => hasher.write_u32(0),
                }
            }
            finish(hasher, 4, instances.len())
        }
        PassKind::Slug { instances, .. } => {
            for slug in instances {
                hasher.write_f32(slug.origin[0]);
                hasher.write_f32(slug.origin[1]);
                hasher.write_linear(slug.linear);
                hasher.write_u32(slug.glyph);
                for b in slug.em_bounds {
                    hasher.write_f32(b);
                }
                hasher.write_oklch(slug.color);
                hasher.write_opt_rect(slug.clip);
                hasher.write_f32(slug.opacity);
            }
            finish(hasher, 5, instances.len())
        }
        PassKind::SrgbaSolids { fills, .. } => {
            for fill in fills {
                hasher.write_u32(u32::from_le_bytes(fill.0));
            }
            finish(hasher, 6, fills.len())
        }
        PassKind::Solids { instances } => {
            for solid in instances {
                hasher.write_rect(solid.bounds);
                match solid.fill {
                    aqua_graph::SolidColor::Oklch(color) => {
                        hasher.write_u32(0);
                        hasher.write_oklch(color);
                    }
                    aqua_graph::SolidColor::Srgba(color) => {
                        hasher.write_u32(1);
                        hasher.write_u32(u32::from_le_bytes(color.0));
                    }
                }
            }
            finish(hasher, 7, instances.len())
        }
        PassKind::Fullscreen { .. }
        | PassKind::Filter { .. }
        | PassKind::Compute { .. }
        | PassKind::Copy { .. }
        | PassKind::Custom(_) => finish(hasher, 0, 0),
    }
}

#[derive(Default)]
pub(crate) struct GeometryCache {
    passes: Vec<Fingerprint>,
    valid: bool,
}

impl GeometryCache {
    pub fn prepare(&mut self, plan: &FramePlan) -> bool {
        let same = self.valid
            && self.passes.len() == plan.passes.len()
            && self
                .passes
                .iter()
                .zip(&plan.passes)
                .all(|(before, after)| *before == fingerprint(&after.kind));
        if same {
            return true;
        }
        self.passes.clear();
        self.passes
            .extend(plan.passes.iter().map(|pass| fingerprint(&pass.kind)));
        self.valid = true;
        false
    }
}
