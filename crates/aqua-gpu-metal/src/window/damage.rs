use aqua_graph::{Extent, FramePlan};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl PixelRect {
    pub fn full(extent: Extent) -> Self {
        Self {
            left: 0,
            top: 0,
            right: extent.width,
            bottom: extent.height,
        }
    }

    pub fn bounded(bounds: aqua_core::geometry::Rect, extent: Extent) -> Self {
        let clamp = |value: f32, limit: u32| (value.max(0.0) as u64).min(limit as u64) as u32;
        let left = clamp(bounds.x.floor(), extent.width);
        let top = clamp(bounds.y.floor(), extent.height);
        Self {
            left,
            top,
            right: clamp((bounds.x + bounds.w).ceil(), extent.width).max(left),
            bottom: clamp((bounds.y + bounds.h).ceil(), extent.height).max(top),
        }
    }

    pub fn is_empty(self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    pub fn area(self) -> u64 {
        match self.is_empty() {
            true => 0,
            false => u64::from(self.right - self.left) * u64::from(self.bottom - self.top),
        }
    }

    pub fn intersect(self, other: PixelRect) -> Self {
        let left = self.left.max(other.left);
        let top = self.top.max(other.top);
        Self {
            left,
            top,
            right: self.right.min(other.right).max(left),
            bottom: self.bottom.min(other.bottom).max(top),
        }
    }

    pub fn union(self, other: PixelRect) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    pub fn to_rect(self) -> aqua_core::geometry::Rect {
        aqua_core::geometry::Rect {
            x: self.left as f32,
            y: self.top as f32,
            w: (self.right - self.left) as f32,
            h: (self.bottom - self.top) as f32,
        }
    }
}

pub fn damage_bounds(damage: &[aqua_core::geometry::Rect], extent: Extent) -> Option<PixelRect> {
    damage
        .iter()
        .map(|rect| PixelRect::bounded(*rect, extent))
        .filter(|rect| !rect.is_empty())
        .reduce(PixelRect::union)
}

pub fn repaint_region(plan: &FramePlan, damage: &[aqua_core::geometry::Rect]) -> Option<PixelRect> {
    let bounds = damage_bounds(damage, plan.extent)?;
    Some(PixelRect::bounded(
        plan.repaint_bounds(bounds.to_rect()),
        plan.extent,
    ))
}
