use std::borrow::Cow;

use aqua_core::Rect;
use aqua_gpu_webgpu::{damage_bounds, Retained};
use aqua_graph::{Extent, FramePlan, PassKind, TextureRef};
use aqua_protocol::TextureRegion;

pub(super) fn prepare<'a>(
    plan: &'a FramePlan,
    damage: Option<&[Rect]>,
) -> (Cow<'a, FramePlan>, TextureRegion) {
    let full = plan.extent.bounds();
    let visible = damage
        .and_then(|rects| damage_bounds(rects, Retained::Current, plan.extent))
        .unwrap_or(full);
    let region = TextureRegion {
        x: visible.x as u32,
        y: visible.y as u32,
        extent: Extent::new(visible.w as u32, visible.h as u32),
    };
    let drawn = plan.repaint_bounds(visible);
    if drawn == full {
        return (Cow::Borrowed(plan), region);
    }
    let mut clipped = plan.clone();
    let restrict = |clip: &mut Option<Rect>| {
        *clip = Some(clip.map_or(drawn, |current| current.intersect(drawn)));
    };
    for pass in &mut clipped.passes {
        if pass.writes.as_slice() != [TextureRef::Surface] {
            continue;
        }
        match &mut pass.kind {
            PassKind::Instanced { instances, .. } => {
                for quad in instances {
                    restrict(&mut quad.clip);
                }
            }
            PassKind::Shadows { instances } => {
                for shadow in instances {
                    restrict(&mut shadow.clip);
                }
            }
            PassKind::Images { instances } => {
                for image in instances {
                    if image.clip_radius == 0.0 {
                        restrict(&mut image.clip);
                    }
                }
            }
            PassKind::Glyphs { instances, .. } => {
                for glyph in instances {
                    restrict(&mut glyph.clip);
                }
            }
            PassKind::Slug { instances, .. } => {
                for glyph in instances {
                    restrict(&mut glyph.clip);
                }
            }
            PassKind::SrgbaSolids { .. }
            | PassKind::Solids { .. }
            | PassKind::Fullscreen { .. }
            | PassKind::Filter { .. }
            | PassKind::Compute { .. }
            | PassKind::Copy { .. }
            | PassKind::Custom(_) => {}
        }
    }
    (Cow::Owned(clipped), region)
}
