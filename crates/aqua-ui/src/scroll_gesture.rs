use aqua_core::{NodeId, Point};

use crate::tree::UiTree;

pub const LATCH_SECS: f64 = 0.3;
const BAND_SHARE: f32 = 0.15;
const BAND_STIFFNESS: f32 = 0.55;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Overscroll {
    #[default]
    Clamp,
    Elastic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ScrollPhysics {
    pub overscroll: Overscroll,
}

impl ScrollPhysics {
    #[must_use]
    pub const fn native() -> Self {
        let overscroll = match cfg!(target_vendor = "apple") {
            true => Overscroll::Elastic,
            false => Overscroll::Clamp,
        };
        Self { overscroll }
    }
}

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

#[must_use]
pub fn band(displacement: f32, excess: f32, extent: f32) -> f32 {
    let limit = (extent * BAND_SHARE).max(1.0);
    let room = (1.0 - displacement.abs() / limit).clamp(0.0, 1.0);
    let pushed = displacement + excess * BAND_STIFFNESS * room;
    pushed.clamp(-limit, limit) - displacement
}

impl UiTree {
    pub fn set_scroll_physics(&mut self, physics: ScrollPhysics) {
        self.scroll_physics = physics;
    }

    #[must_use]
    pub fn scroll_physics(&self) -> ScrollPhysics {
        self.scroll_physics
    }

    pub fn take_overscroll(&mut self) -> Vec<(NodeId, Point)> {
        std::mem::take(&mut self.overscroll)
    }

    pub(crate) fn queue_overscroll(&mut self, node: NodeId, excess: Point) {
        let range = self.scroll_limit(node);
        let along = |excess: f32, range: f32| match range > 0.0 && excess.abs() > 0.01 {
            true => excess,
            false => 0.0,
        };
        let excess = Point::new(along(excess.x, range.x), along(excess.y, range.y));
        let elastic = self.scroll_physics.overscroll == Overscroll::Elastic;
        if elastic && excess != Point::ZERO {
            self.overscroll.push((node, excess));
        }
    }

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
