use aqua_core::{Gesture, Phase, Point, ScrollPhase};

const SCALE_NOISE: f32 = 0.001;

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
        let next = match (status, self.stage) {
            (Status::Touched, _) => Stage::Undecided,
            (Status::Coasting, Stage::Panning) => Stage::Released,
            (Status::Coasting, Stage::Pinching) => Stage::Spent,
            (Status::Coasting, stage) => stage,
            (Status::Settled, _) => Stage::Idle,
        };
        let ended = match self.stage {
            stage if stage == next => None,
            Stage::Panning => Some(scroll(Point::ZERO, ScrollPhase::Contact(Phase::Ended))),
            Stage::Pinching => Some(magnify(1.0, Phase::Ended)),
            Stage::Coasting => Some(scroll(Point::ZERO, ScrollPhase::Momentum(Phase::Ended))),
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
        let pinched = ratio.is_finite() && (ratio - 1.0).abs() > SCALE_NOISE;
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
        self.last = now;
        motions
    }
}
