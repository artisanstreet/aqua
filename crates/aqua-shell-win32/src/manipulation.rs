use aqua_core::{Gesture, Phase, Point, ScrollPhase};

const SCALE_NOISE: f32 = 0.001;
const ROTATION_NOISE: f32 = 0.001;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Touched,
    Coasting,
    Settled,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub scale: f32,
    pub x: f32,
    pub y: f32,
}

impl Transform {
    pub const IDENTITY: Self = Self {
        scale: 1.0,
        x: 0.0,
        y: 0.0,
    };
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Motion {
    Scroll { by: Point, phase: ScrollPhase },
    Gesture { gesture: Gesture, phase: Phase },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Idle,
    Undecided,
    Panning,
    Pinching,
    Released,
    Coasting,
    Spent,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Manipulation {
    stage: Stage,
    last: Transform,
}

impl Default for Manipulation {
    fn default() -> Self {
        Self {
            stage: Stage::Idle,
            last: Transform::IDENTITY,
        }
    }
}

fn scroll(by: Point, phase: ScrollPhase) -> Motion {
    Motion::Scroll { by, phase }
}

fn magnify(ratio: f32, phase: Phase) -> Motion {
    Motion::Gesture {
        gesture: Gesture::Magnify { ratio },
        phase,
    }
}

impl Manipulation {
    pub fn is_moving(&self) -> bool {
        self.stage != Stage::Idle
    }

    pub fn status(&mut self, status: Status) -> Option<Motion> {
        self.transition(status, Phase::Ended)
    }

    fn transition(&mut self, status: Status, finish: Phase) -> Option<Motion> {
        let next = match (status, self.stage) {
            (Status::Touched, _) => Stage::Undecided,
            (Status::Coasting, Stage::Panning) => Stage::Released,
            (Status::Coasting, Stage::Undecided | Stage::Pinching) => Stage::Spent,
            (Status::Coasting, stage) => stage,
            (Status::Settled, _) => Stage::Idle,
        };
        let ended = match self.stage {
            stage if stage == next => None,
            Stage::Panning => Some(scroll(Point::ZERO, ScrollPhase::Contact(finish))),
            Stage::Pinching => Some(magnify(1.0, finish)),
            Stage::Coasting => Some(scroll(Point::ZERO, ScrollPhase::Momentum(finish))),
            Stage::Idle | Stage::Undecided | Stage::Released | Stage::Spent => None,
        };
        self.stage = next;
        if next == Stage::Idle {
            self.last = Transform::IDENTITY;
        }
        ended
    }

    pub fn moved(&mut self, now: Transform) -> Vec<Motion> {
        let ratio = now.scale / self.last.scale;
        let pinched = ratio.is_finite() && ratio > 0.0 && (ratio - 1.0).abs() > SCALE_NOISE;
        let by = Point::new(self.last.x - now.x, self.last.y - now.y);
        let panned = by != Point::ZERO;
        let (motions, next) = match self.stage {
            Stage::Undecided if pinched => (vec![magnify(ratio, Phase::Began)], Stage::Pinching),
            Stage::Panning if pinched => (
                vec![
                    scroll(Point::ZERO, ScrollPhase::Contact(Phase::Ended)),
                    magnify(ratio, Phase::Began),
                ],
                Stage::Pinching,
            ),
            Stage::Pinching if pinched => (vec![magnify(ratio, Phase::Changed)], Stage::Pinching),
            Stage::Undecided if panned => (
                vec![scroll(by, ScrollPhase::Contact(Phase::Began))],
                Stage::Panning,
            ),
            Stage::Panning if panned => (
                vec![scroll(by, ScrollPhase::Contact(Phase::Changed))],
                Stage::Panning,
            ),
            Stage::Released if panned => (
                vec![scroll(by, ScrollPhase::Momentum(Phase::Began))],
                Stage::Coasting,
            ),
            Stage::Coasting if panned => (
                vec![scroll(by, ScrollPhase::Momentum(Phase::Changed))],
                Stage::Coasting,
            ),
            _ => return Vec::new(),
        };
        self.stage = next;
        self.last = Transform {
            scale: if pinched { now.scale } else { self.last.scale },
            ..now
        };
        motions
    }
}

#[derive(Debug, Default)]
pub struct Interaction {
    movement: Manipulation,
    rotation: Option<f32>,
}

fn rotate(clockwise_radians: f32, phase: Phase) -> Motion {
    Motion::Gesture {
        gesture: Gesture::Rotate { clockwise_radians },
        phase,
    }
}

impl Interaction {
    pub fn status(&mut self, status: Status) -> Vec<Motion> {
        self.transition(status, Phase::Ended)
    }

    pub fn cancel(&mut self) -> Vec<Motion> {
        self.transition(Status::Settled, Phase::Cancelled)
    }

    fn transition(&mut self, status: Status, finish: Phase) -> Vec<Motion> {
        let linear = self.movement.transition(status, finish);
        if status == Status::Touched {
            self.movement.last = Transform::IDENTITY;
        }
        linear
            .into_iter()
            .chain(self.rotation.take().map(|_| rotate(0.0, finish)))
            .collect()
    }

    pub fn moved(&mut self, mut now: Transform, radians: f32) -> Vec<Motion> {
        let delta = radians - self.rotation.unwrap_or(0.0);
        let rotating = matches!(
            self.movement.stage,
            Stage::Undecided | Stage::Panning | Stage::Pinching
        ) && delta.is_finite()
            && delta.abs() > ROTATION_NOISE;
        let mut motions = Vec::new();
        if rotating || self.rotation.is_some() {
            if self.movement.stage == Stage::Panning {
                motions.extend(self.movement.status(Status::Touched));
            }
            now.x = self.movement.last.x;
            now.y = self.movement.last.y;
        }
        motions.extend(self.movement.moved(now));
        if rotating {
            let phase = match self.rotation.replace(radians) {
                None => Phase::Began,
                Some(_) => Phase::Changed,
            };
            motions.push(rotate(delta, phase));
        }
        motions
    }
}
