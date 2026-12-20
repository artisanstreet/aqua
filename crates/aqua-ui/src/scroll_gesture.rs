use aqua_core::{NodeId, Point};

use crate::tree::UiTree;

pub const LATCH_SECS: f64 = 0.3;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum ScrollGesture {
    #[default]
    Idle,
    Latched {
        node: NodeId,
        last: f64,
    },
}

impl ScrollGesture {
    #[must_use]
    pub fn latched(self, now: f64) -> Option<NodeId> {
        match self {
            Self::Latched { node, last } if now - last <= LATCH_SECS && now >= last => Some(node),
            Self::Latched { .. } | Self::Idle => None,
        }
    }

    #[must_use]
    pub fn record(self, node: NodeId, now: f64) -> Self {
        Self::Latched { node, last: now }
    }
}

impl UiTree {
    #[must_use]
    pub fn scroll_gesture(&self) -> ScrollGesture {
        self.scroll_gesture
    }

    #[must_use]
    pub fn latched_scroller(&self) -> Option<NodeId> {
        self.scroll_gesture
            .latched(self.control_clock())
            .filter(|node| {
                self.scroll_offset(*node).is_some()
                    && self.in_modal_domain(*node)
                    && !self.is_disabled(*node)
            })
    }

    pub fn wheel_target(&mut self, at: Point, delta: Point) -> Option<NodeId> {
        self.latched_scroller().or_else(|| {
            crate::events::scroll_target(
                self,
                at,
                aqua_core::ScrollDelta {
                    x: delta.x,
                    y: delta.y,
                },
            )
        })
    }

    pub fn note_scroll(&mut self, node: NodeId) {
        self.scroll_gesture = self.scroll_gesture.record(node, self.control_clock());
    }
}
