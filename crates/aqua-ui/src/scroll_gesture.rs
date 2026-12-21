use aqua_core::{NodeId, Phase, Point, ScrollPhase, ScrollSource};

use crate::tree::UiTree;

pub const LATCH_SECS: f64 = 0.3;
pub const LIFT_SECS: f64 = 0.06;
const SAMPLE_SECS: f64 = 0.1;
const FLING_MIN_SPEED: f32 = 120.0;
pub const FLING_DECAY_SECS: f32 = 0.325;
pub const FLING_SECS: f64 = FLING_DECAY_SECS as f64 / 0.22;
const BAND_SHARE: f32 = 0.15;
const BAND_STIFFNESS: f32 = 0.55;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Overscroll {
    #[default]
    Clamp,
    Elastic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Momentum {
    #[default]
    System,
    Synthesized,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ScrollPhysics {
    pub overscroll: Overscroll,
    pub momentum: Momentum,
}

impl ScrollPhysics {
    #[must_use]
    pub const fn native() -> Self {
        let overscroll = match cfg!(target_vendor = "apple") {
            true => Overscroll::Elastic,
            false => Overscroll::Clamp,
        };
        let momentum = match cfg!(target_os = "linux") {
            true => Momentum::Synthesized,
            false => Momentum::System,
        };
        Self {
            overscroll,
            momentum,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum ScrollGesture {
    #[default]
    Idle,
    Touching {
        node: NodeId,
        source: ScrollSource,
        last: f64,
        velocity: Point,
    },
    Contact {
        node: NodeId,
        last: f64,
        velocity: Point,
    },
    Released {
        node: NodeId,
        last: f64,
        velocity: Point,
    },
    Momentum {
        node: NodeId,
    },
    Lifted {
        node: NodeId,
        last: f64,
    },
    Coasting {
        node: NodeId,
        last: f64,
        until: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fling {
    pub node: NodeId,
    pub distance: Point,
}

impl ScrollGesture {
    #[must_use]
    pub fn latched(self, now: f64) -> Option<NodeId> {
        match self {
            Self::Contact { node, .. } | Self::Momentum { node } => Some(node),
            Self::Touching { node, last, .. }
            | Self::Released { node, last, .. }
            | Self::Lifted { node, last }
            | Self::Coasting { node, last, .. }
                if now - last <= LATCH_SECS && now >= last =>
            {
                Some(node)
            }
            _ => None,
        }
    }

    #[must_use]
    pub fn coasting(self, now: f64) -> Option<NodeId> {
        match self {
            Self::Coasting { node, until, .. } if now < until => Some(node),
            _ => None,
        }
    }

    #[must_use]
    pub fn caught(self) -> Self {
        match self {
            Self::Coasting { node, last, .. } => Self::Lifted { node, last },
            other => other,
        }
    }

    #[must_use]
    pub fn record(self, node: NodeId, source: ScrollSource, now: f64, delta: Point) -> Self {
        let prior = match self {
            Self::Touching {
                node,
                source,
                last,
                velocity,
            } => Some((node, source, last, velocity)),
            Self::Contact {
                node,
                last,
                velocity,
            } => Some((node, ScrollSource::Fingers, last, velocity)),
            _ => None,
        };
        let velocity = match prior {
            Some((latched, previous, last, velocity))
                if latched == node
                    && previous == source
                    && now > last
                    && now - last <= SAMPLE_SECS =>
            {
                let elapsed = (now - last) as f32;
                let sample = Point::new(delta.x / elapsed, delta.y / elapsed);
                Point::new(
                    sample.x * 0.6 + velocity.x * 0.4,
                    sample.y * 0.6 + velocity.y * 0.4,
                )
            }
            _ => Point::ZERO,
        };
        Self::Touching {
            node,
            source,
            last: now,
            velocity,
        }
    }

    fn phased(self, phase: ScrollPhase, now: f64, physics: ScrollPhysics) -> Self {
        match phase {
            ScrollPhase::NotReported => self,
            ScrollPhase::Contact(Phase::Began | Phase::Changed) => match self {
                Self::Touching {
                    node,
                    source: ScrollSource::Fingers,
                    last,
                    velocity,
                } => Self::Contact {
                    node,
                    last,
                    velocity,
                },
                other => other,
            },
            ScrollPhase::Contact(Phase::Ended) => match self {
                Self::Contact {
                    node,
                    last,
                    velocity,
                }
                | Self::Touching {
                    node,
                    source: ScrollSource::Fingers,
                    last,
                    velocity,
                } if physics.momentum == Momentum::Synthesized && now - last <= SAMPLE_SECS => {
                    Self::Released {
                        node,
                        last: now,
                        velocity,
                    }
                }
                other => other
                    .latched(now)
                    .map_or(Self::Idle, |node| Self::Lifted { node, last: now }),
            },
            ScrollPhase::Momentum(Phase::Began | Phase::Changed) => self
                .latched(now)
                .map_or(Self::Idle, |node| Self::Momentum { node }),
            ScrollPhase::Contact(Phase::Cancelled)
            | ScrollPhase::Momentum(Phase::Ended | Phase::Cancelled) => Self::Idle,
        }
    }

    #[must_use]
    pub fn lift_deadline(self, physics: ScrollPhysics) -> Option<f64> {
        match (self, physics.momentum) {
            (Self::Released { last, .. }, Momentum::Synthesized) => Some(last),
            (
                Self::Touching {
                    source: ScrollSource::Fingers,
                    last,
                    ..
                },
                Momentum::Synthesized,
            ) => Some(last + LIFT_SECS),
            _ => None,
        }
    }

    #[must_use]
    pub fn lift(self, now: f64, physics: ScrollPhysics) -> (Self, Option<Fling>) {
        let Some(deadline) = self.lift_deadline(physics) else {
            return (self, None);
        };
        let (Self::Touching {
            node,
            last,
            velocity,
            ..
        }
        | Self::Released {
            node,
            last,
            velocity,
        }) = self
        else {
            unreachable!("lift deadline exists only while fingers are touching");
        };
        if now < deadline {
            return (self, None);
        }
        match velocity.x.hypot(velocity.y) >= FLING_MIN_SPEED {
            true => (
                Self::Coasting {
                    node,
                    last,
                    until: now + FLING_SECS,
                },
                Some(Fling {
                    node,
                    distance: Point::new(
                        velocity.x * FLING_DECAY_SECS,
                        velocity.y * FLING_DECAY_SECS,
                    ),
                }),
            ),
            false => (Self::Lifted { node, last }, None),
        }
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
    pub(crate) fn with_scroll_phase(
        &mut self,
        phase: ScrollPhase,
        apply: impl FnOnce(&mut Self) -> bool,
    ) -> bool {
        if phase == ScrollPhase::Contact(Phase::Began)
            || matches!(phase, ScrollPhase::NotReported)
                && matches!(
                    self.scroll_gesture,
                    ScrollGesture::Contact { .. } | ScrollGesture::Momentum { .. }
                )
        {
            self.scroll_gesture = ScrollGesture::Idle;
        }
        let consumed = apply(self);
        self.scroll_gesture =
            self.scroll_gesture
                .phased(phase, self.control_clock(), self.scroll_physics);
        consumed
    }

    pub fn set_scroll_physics(&mut self, physics: ScrollPhysics) {
        self.scroll_physics = physics;
    }

    #[must_use]
    pub fn scroll_physics(&self) -> ScrollPhysics {
        self.scroll_physics
    }

    #[must_use]
    pub fn scroll_gesture(&self) -> ScrollGesture {
        self.scroll_gesture
    }

    pub fn take_overscroll(&mut self) -> Vec<(NodeId, Point)> {
        std::mem::take(&mut self.overscroll)
    }

    #[must_use]
    pub fn scroll_lift_deadline(&self) -> Option<f64> {
        self.scroll_gesture.lift_deadline(self.scroll_physics)
    }

    pub fn lift_scroll_gesture(&mut self) -> Option<Fling> {
        let (gesture, fling) = self
            .scroll_gesture
            .lift(self.control_clock(), self.scroll_physics);
        self.scroll_gesture = gesture;
        fling.filter(|fling| self.scroll_offset(fling.node).is_some())
    }

    pub fn stop_coasting(&mut self) -> Option<NodeId> {
        let node = self.scroll_gesture.coasting(self.control_clock())?;
        self.scroll_gesture = self.scroll_gesture.caught();
        Some(node)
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
                aqua_core::ScrollDelta::Pixels {
                    x: delta.x,
                    y: delta.y,
                },
            )
        })
    }

    pub fn note_scroll(&mut self, node: NodeId, source: ScrollSource, delta: Point) {
        self.scroll_gesture = self
            .scroll_gesture
            .record(node, source, self.control_clock(), delta);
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
}
