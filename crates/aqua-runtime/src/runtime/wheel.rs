use aqua_core::{InputEvent, Point};

use aqua_ui::scroll_gesture;

use super::Runtime;
use crate::glide;

fn moved_by(before: Point, after: Point) -> Point {
    Point::new(after.x - before.x, after.y - before.y)
}

impl Runtime {
    pub(super) fn begin_wheel(&mut self, event: &InputEvent) -> bool {
        let InputEvent::Scroll { at, delta, .. } = event else {
            return false;
        };
        let Some(pixels) = glide::notch_pixels(*delta) else {
            return false;
        };
        if self.host.service().modal_blocker().is_some() {
            return false;
        }
        let Some(node) = self.tree.wheel_target(*at, pixels) else {
            return false;
        };
        let Some(before) = self.tree.scroll_offset(node) else {
            return false;
        };
        self.tree.note_scroll(node);
        let max = self.tree.scroll_limit(node);
        let target = Point::new(
            (before.x + pixels.x).clamp(0.0, max.x.max(0.0)),
            (before.y + pixels.y).clamp(0.0, max.y.max(0.0)),
        );
        let moved = self.tree.scroll_to(node, target);
        let applied = self
            .tree
            .scroll_offset(node)
            .map_or(Point::ZERO, |after| moved_by(before, after));
        if moved && applied != Point::ZERO {
            self.glides.push(node, applied);
            self.extend_selection_after_scroll();
        }
        true
    }

    pub(super) fn settle_overscroll(&mut self) {
        for (node, excess) in self.tree.take_overscroll() {
            let Some(view) = self.tree.rect(node) else {
                continue;
            };
            let tracks = &self.presented_tracks;
            let shift = self.glides.shift(node, |track| tracks.value(track));
            let push = Point::new(
                -scroll_gesture::band(-shift.x, excess.x, view.w),
                -scroll_gesture::band(-shift.y, excess.y, view.h),
            );
            if push != Point::ZERO {
                self.glides.push(node, push);
            }
        }
    }
}
