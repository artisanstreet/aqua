use crate::scene::{DisplayItem, Rect};

pub const MAX_PRECISE_REGIONS: usize = 64;

/// Why a region needs work. Paint invalidation implies damage; damage alone
/// (e.g. a scroll offset or overlay move) does not imply re-rasterization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvalidationReason {
    ContentChanged,
    GeometryMoved,
    EffectParamChanged,
    BackdropDependencyChanged,
    ScaleChanged,
    StructuralChanged,
}

#[derive(Clone, Debug)]
pub struct DamageSet {
    /// Regions needing re-composition this frame (physical pixels).
    pub damage: Vec<Rect>,
    /// Regions needing re-rasterization. Every entry must also be covered
    /// by `damage` (checked in tests).
    pub raster_invalid: Vec<Rect>,
    pub reasons: Vec<InvalidationReason>,
    /// Conservative whole-frame invalidation. When true, `damage` and
    /// `raster_invalid` are exactly `[frame]` and partial regions are
    /// irrelevant. Structural and scale changes set this.
    pub full: bool,
    /// Frame size in physical pixels (meaningful when `full`).
    pub frame: Rect,
}

impl Default for DamageSet {
    fn default() -> Self {
        Self {
            damage: Vec::new(),
            raster_invalid: Vec::new(),
            reasons: Vec::new(),
            full: false,
            frame: Rect {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0,
            },
        }
    }
}

impl DamageSet {
    pub fn is_clean(&self) -> bool {
        !self.full && self.damage.is_empty()
    }

    /// Coalesce overlapping regions to bound the region count. Full-frame
    /// sets are already minimal and untouched.
    pub fn coalesce(&mut self, max_regions: usize) {
        if self.full {
            return;
        }
        coalesce_into(&mut self.damage, max_regions);
        coalesce_into(&mut self.raster_invalid, max_regions);
    }

    pub fn bounding_box(&self) -> Option<Rect> {
        if self.full {
            return Some(self.frame);
        }
        self.damage.iter().fold(None, |acc: Option<Rect>, &r| {
            Some(match acc {
                None => r,
                Some(a) => a.union(r),
            })
        })
    }
}

fn area(rect: Rect) -> f32 {
    rect.w * rect.h
}

fn contains(outer: Rect, inner: Rect) -> bool {
    outer.x <= inner.x
        && outer.y <= inner.y
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom()
}

fn absorb(regions: &mut Vec<Rect>, rect: Rect) {
    if rect.is_empty() || regions.iter().any(|region| contains(*region, rect)) {
        return;
    }
    regions.retain(|region| !contains(rect, *region));
    if regions.len() < MAX_PRECISE_REGIONS {
        regions.push(rect);
        return;
    }
    let cheapest = regions
        .iter()
        .enumerate()
        .map(|(index, region)| (index, area(region.union(rect)) - area(*region)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
        .expect("invariant: a full region list is not empty");
    regions[cheapest] = regions[cheapest].union(rect);
}

fn coalesce_into(regions: &mut Vec<Rect>, max_regions: usize) {
    if regions.len() <= max_regions {
        return;
    }
    if regions.len() > MAX_PRECISE_REGIONS {
        let overflow = regions.split_off(MAX_PRECISE_REGIONS);
        overflow.into_iter().for_each(|rect| absorb(regions, rect));
    }
    loop {
        if regions.len() <= max_regions {
            break;
        }
        let mut best: Option<(usize, usize)> = None;
        let mut best_cost = f32::INFINITY;
        for i in 0..regions.len() {
            for j in (i + 1)..regions.len() {
                let u = regions[i].union(regions[j]);
                let cost = u.w * u.h - regions[i].w * regions[i].h - regions[j].w * regions[j].h;
                if cost < best_cost {
                    best_cost = cost;
                    best = Some((i, j));
                }
            }
        }
        match best {
            Some((i, j)) => {
                let u = regions[i].union(regions[j]);
                regions[i] = u;
                regions.swap_remove(j);
            }
            None => break,
        }
    }
}

/// Accumulates damage for one frame from scene changes.
#[derive(Debug)]
pub struct DamageTracker {
    set: DamageSet,
    /// Scale factor logical -> physical used for the accumulated set.
    scale: f32,
    frame_phys: Rect,
}

impl DamageTracker {
    pub fn new(scale: f32) -> Self {
        Self {
            set: DamageSet::default(),
            scale,
            frame_phys: Rect {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0,
            },
        }
    }

    pub fn set_frame_size(&mut self, width_phys: f32, height_phys: f32) {
        self.frame_phys = Rect {
            x: 0.0,
            y: 0.0,
            w: width_phys,
            h: height_phys,
        };
        self.set.frame = self.frame_phys;
    }

    pub fn invalidate_full(&mut self, reason: InvalidationReason) {
        self.set.full = true;
        self.set.reasons.push(reason);
    }

    fn mark(&mut self, rect: Rect) {
        absorb(&mut self.set.damage, rect);
        absorb(&mut self.set.raster_invalid, rect);
    }

    pub fn set_scale(&mut self, scale: f32) {
        if (scale - self.scale).abs() > f32::EPSILON {
            // Whole-frame invalidation on scale change: raster caches keyed
            // on physical pixels are all stale (damage AND raster).
            self.invalidate_full(InvalidationReason::ScaleChanged);
            self.scale = scale;
        }
    }

    /// Record a changed item.
    ///
    /// INVARIANT: both the item's own footprint and `old_effect_bounds` must
    /// already include effect expansion (shadow offset+blur, blur padding).
    /// The renderer guarantees this via effect-inclusive bounds helpers; a
    /// bare content rect here would under-cover and is a caller bug.
    pub fn record_change(&mut self, new_item: &DisplayItem, old_effect_bounds: Option<Rect>) {
        if self.set.full {
            self.set.reasons.push(reason_of(new_item));
            return;
        }
        let s = self.scale;
        let to_phys = |r: Rect| Rect {
            x: r.x * s,
            y: r.y * s,
            w: r.w * s,
            h: r.h * s,
        };
        match new_item {
            DisplayItem::VectorPath { .. }
            | DisplayItem::TriangleMesh { .. }
            | DisplayItem::Shader { .. }
            | DisplayItem::Shape { .. }
            | DisplayItem::SvgMask { .. }
            | DisplayItem::TransformedSvg { .. }
            | DisplayItem::HslaShadow { .. }
            | DisplayItem::HslaBorder { .. }
            | DisplayItem::BackgroundPaint { .. }
            | DisplayItem::Quad { .. }
            | DisplayItem::Shadow { .. }
            | DisplayItem::Image { .. }
            | DisplayItem::Vector { .. }
            | DisplayItem::SrgbaRect { .. }
            | DisplayItem::Rect { .. }
            | DisplayItem::External { .. } => {
                // Footprints are effect-inclusive by caller invariant; the
                // item itself carries no separate bounds here, so the caller
                // must use record_rect_change for precise rects. Fall back to
                // full to stay correct.
                let _ = (to_phys, old_effect_bounds);
                self.invalidate_full(reason_of(new_item));
            }
            DisplayItem::BackdropBlur { .. }
            | DisplayItem::BackdropBlurRounded { .. }
            | DisplayItem::BackdropBlurPath { .. } => {
                self.invalidate_full(reason_of(new_item));
            }
            DisplayItem::Text { .. } => {
                // Unmeasured text through this path is never precise: the
                // renderer must use record_text_change with measured ink.
                self.invalidate_full(InvalidationReason::ContentChanged);
            }
            DisplayItem::PushTextColorMap(_)
            | DisplayItem::PopTextColorMap
            | DisplayItem::PushHslTextColorMap(_)
            | DisplayItem::PushHslTextShimmer(_)
            | DisplayItem::PopHslTextColorMap
            | DisplayItem::PushHslTextColor(_)
            | DisplayItem::PopHslTextColor
            | DisplayItem::PushTextOpacity(_)
            | DisplayItem::PopTextOpacity
            | DisplayItem::PushHslaTextSelection(_)
            | DisplayItem::PopHslaTextSelection
            | DisplayItem::PushSourceHslTextColor(_)
            | DisplayItem::PopSourceHslTextColor
            | DisplayItem::PushQuadPulse(_)
            | DisplayItem::PopQuadPulse
            | DisplayItem::PushSpin(_)
            | DisplayItem::PopSpin
            | DisplayItem::PushContentBlur { .. }
            | DisplayItem::PopContentBlur
            | DisplayItem::PushRoundedClip { .. }
            | DisplayItem::PushPathClip { .. }
            | DisplayItem::PushClip { .. }
            | DisplayItem::PushContentMask { .. }
            | DisplayItem::PushOpacity(_)
            | DisplayItem::PopClip
            | DisplayItem::PopOpacity
            | DisplayItem::PushTransform(_)
            | DisplayItem::PopTransform => {
                self.invalidate_full(InvalidationReason::StructuralChanged);
            }
        }
    }

    fn physical(&self, rect: Rect) -> Rect {
        Rect {
            x: rect.x * self.scale,
            y: rect.y * self.scale,
            w: rect.w * self.scale,
            h: rect.h * self.scale,
        }
    }

    pub fn record_rect_change(&mut self, new_footprint: Rect, old_footprint: Option<Rect>) {
        self.set.reasons.push(InvalidationReason::ContentChanged);
        if self.set.full {
            return;
        }
        let new = self.physical(new_footprint);
        self.mark(new);
        if let Some(old) = old_footprint {
            let old = self.physical(old);
            self.mark(old);
        }
    }

    pub fn record_text_change(&mut self, old_ink: Option<Rect>, new_ink: Rect) {
        self.record_rect_change(new_ink, old_ink);
    }

    pub fn record_backdrop_dependency(&mut self, blur_bounds_logical: Rect) {
        if self.set.full {
            return;
        }
        self.set
            .reasons
            .push(InvalidationReason::BackdropDependencyChanged);
        let blur = self.physical(blur_bounds_logical);
        absorb(&mut self.set.damage, blur);
    }

    /// True when accumulated damage overlaps `phys_bounds`: used to decide
    /// whether an unchanged blur region must recompute against new backdrop.
    /// A `full` set overlaps everything.
    pub fn damage_overlaps(&self, phys_bounds: Rect) -> bool {
        if self.set.full {
            return true;
        }
        self.set
            .damage
            .iter()
            .any(|d| rects_overlap(*d, phys_bounds))
    }

    pub fn take(&mut self) -> DamageSet {
        let mut out = DamageSet {
            damage: Vec::new(),
            raster_invalid: Vec::new(),
            reasons: Vec::new(),
            full: self.set.full,
            frame: self.frame_phys,
        };
        std::mem::swap(&mut out.damage, &mut self.set.damage);
        std::mem::swap(&mut out.raster_invalid, &mut self.set.raster_invalid);
        std::mem::swap(&mut out.reasons, &mut self.set.reasons);
        self.set.full = false;
        if out.full {
            out.damage = vec![self.frame_phys];
            out.raster_invalid = vec![self.frame_phys];
        }
        out.coalesce(16);
        out
    }
}

fn reason_of(item: &DisplayItem) -> InvalidationReason {
    match item {
        DisplayItem::BackdropBlur { .. }
        | DisplayItem::BackdropBlurRounded { .. }
        | DisplayItem::BackdropBlurPath { .. } => InvalidationReason::EffectParamChanged,
        DisplayItem::PushTextColorMap(_)
        | DisplayItem::PopTextColorMap
        | DisplayItem::PushHslTextColorMap(_)
        | DisplayItem::PushHslTextShimmer(_)
        | DisplayItem::PopHslTextColorMap
        | DisplayItem::PushHslTextColor(_)
        | DisplayItem::PopHslTextColor
        | DisplayItem::PushTextOpacity(_)
        | DisplayItem::PopTextOpacity
        | DisplayItem::PushHslaTextSelection(_)
        | DisplayItem::PopHslaTextSelection
        | DisplayItem::PushSourceHslTextColor(_)
        | DisplayItem::PopSourceHslTextColor
        | DisplayItem::PushQuadPulse(_)
        | DisplayItem::PopQuadPulse
        | DisplayItem::PushSpin(_)
        | DisplayItem::PopSpin
        | DisplayItem::PushContentBlur { .. }
        | DisplayItem::PopContentBlur
        | DisplayItem::PushRoundedClip { .. }
        | DisplayItem::PushPathClip { .. }
        | DisplayItem::PushClip { .. }
        | DisplayItem::PushContentMask { .. }
        | DisplayItem::PushOpacity(_)
        | DisplayItem::PopClip
        | DisplayItem::PopOpacity
        | DisplayItem::PushTransform(_)
        | DisplayItem::PopTransform => InvalidationReason::StructuralChanged,
        _ => InvalidationReason::ContentChanged,
    }
}

fn rects_overlap(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::DisplayItem;
    use aqua_core::Oklch;

    fn red() -> Oklch {
        Oklch::from_hex("#ff0000").unwrap()
    }

    #[test]
    fn clean_tracker_reports_no_work() {
        let mut t = DamageTracker::new(1.0);
        assert!(t.take().is_clean());
    }

    #[test]
    fn rect_change_covers_old_and_new_effect_bounds() {
        let mut t = DamageTracker::new(2.0);
        t.set_frame_size(800.0, 600.0);
        // Effect-inclusive footprints: content rect + shadow (offset 4, blur 6).
        t.record_rect_change(
            Rect {
                x: 10.0,
                y: 10.0,
                w: 30.0,
                h: 30.0,
            },
            Some(Rect {
                x: 50.0,
                y: 50.0,
                w: 30.0,
                h: 30.0,
            }),
        );
        let set = t.take();
        assert!(!set.is_clean());
        assert!(!set.full);
        assert_eq!(set.damage.len(), 2);
        assert_eq!(set.damage[0].x, 20.0); // scale 2
        for r in &set.raster_invalid {
            assert!(set.damage.iter().any(|d| {
                d.x <= r.x && d.y <= r.y && d.x + d.w >= r.x + r.w && d.y + d.h >= r.y + r.h
            }));
        }
    }

    #[test]
    fn text_change_repaints_old_and_new_ink() {
        let mut t = DamageTracker::new(1.0);
        t.set_frame_size(800.0, 600.0);
        t.record_text_change(
            Some(Rect {
                x: 0.0,
                y: 0.0,
                w: 60.0,
                h: 20.0,
            }),
            Rect {
                x: 100.0,
                y: 100.0,
                w: 80.0,
                h: 20.0,
            },
        );
        let set = t.take();
        assert_eq!(set.damage.len(), 2);
        // Old region covered: no ghosting.
        assert!(set.damage.iter().any(|d| d.x == 0.0 && d.w == 60.0));
        assert!(set.damage.iter().any(|d| d.x == 100.0 && d.w == 80.0));
    }

    #[test]
    fn structural_change_is_full_not_empty() {
        let mut t = DamageTracker::new(1.0);
        t.set_frame_size(400.0, 300.0);
        t.record_change(&DisplayItem::PushOpacity(0.5), None);
        let set = t.take();
        assert!(set.full);
        assert!(!set.is_clean());
        assert_eq!(
            set.bounding_box(),
            Some(Rect {
                x: 0.0,
                y: 0.0,
                w: 400.0,
                h: 300.0
            })
        );
        assert!(!set.raster_invalid.is_empty());
    }

    #[test]
    fn scale_change_invalidates_raster_too() {
        let mut t = DamageTracker::new(1.0);
        t.set_frame_size(400.0, 300.0);
        t.set_scale(2.0);
        let set = t.take();
        assert!(set.full);
        assert!(set.reasons.contains(&InvalidationReason::ScaleChanged));
        assert!(!set.raster_invalid.is_empty());
    }

    #[test]
    fn unmeasured_text_path_is_full() {
        let mut t = DamageTracker::new(1.0);
        t.set_frame_size(400.0, 300.0);
        t.record_change(
            &DisplayItem::Text {
                gradient: None,
                at: [0.0, 0.0],
                run: crate::scene::TextRun { id: 1, revision: 1 },
                color: red(),
                opacity: 1.0,
            },
            None,
        );
        assert!(t.take().full);
    }

    #[test]
    fn coalesce_bounds_region_count() {
        let mut set = DamageSet::default();
        for i in 0..40 {
            set.damage.push(Rect {
                x: i as f32 * 5.0,
                y: 0.0,
                w: 4.0,
                h: 4.0,
            });
        }
        set.coalesce(16);
        assert!(set.damage.len() <= 16);
    }

    #[test]
    fn mass_invalidation_merges_into_bounded_precise_regions() {
        let mut t = DamageTracker::new(1.0);
        t.set_frame_size(4096.0, 4096.0);
        let changed: Vec<Rect> = (0..10_000)
            .map(|i| Rect {
                x: (i % 2) as f32 * 3000.0 + (i % 7) as f32,
                y: (i / 2) as f32 * 0.8,
                w: 4.0,
                h: 4.0,
            })
            .collect();
        changed
            .iter()
            .for_each(|rect| t.record_rect_change(*rect, None));
        let set = t.take();
        assert!(!set.full);
        assert!(set.damage.len() <= 16);
        assert!(changed.iter().all(|rect| set.damage.iter().any(|d| {
            d.x <= rect.x
                && d.y <= rect.y
                && d.right() >= rect.right()
                && d.bottom() >= rect.bottom()
        })));
        let covered: f32 = set.damage.iter().map(|d| d.w * d.h).sum();
        assert!(covered < 4096.0 * 4096.0 * 0.01, "{covered}");
    }

    #[test]
    fn a_change_inside_already_damaged_area_adds_no_region() {
        let mut t = DamageTracker::new(1.0);
        t.set_frame_size(800.0, 600.0);
        let viewport = Rect {
            x: 100.0,
            y: 50.0,
            w: 400.0,
            h: 300.0,
        };
        let row = Rect {
            x: 120.0,
            y: 80.0,
            w: 300.0,
            h: 30.0,
        };
        t.record_rect_change(row, None);
        t.record_rect_change(viewport, Some(viewport));
        t.record_rect_change(row, Some(Rect { w: 0.0, ..row }));
        let set = t.take();
        assert_eq!(set.damage, vec![viewport]);
        assert_eq!(set.raster_invalid, vec![viewport]);
    }

    #[test]
    fn coalescing_a_large_set_keeps_separate_clusters_apart() {
        let mut set = DamageSet::default();
        for i in 0..500 {
            let x = match i % 2 {
                0 => 0.0,
                _ => 3000.0,
            };
            set.damage.push(Rect {
                x,
                y: (i / 2) as f32,
                w: 4.0,
                h: 4.0,
            });
        }
        set.coalesce(16);
        assert!(set.damage.len() <= 16);
        assert!(set.damage.iter().all(|d| d.w <= 4.0), "{:?}", set.damage);
    }
}
