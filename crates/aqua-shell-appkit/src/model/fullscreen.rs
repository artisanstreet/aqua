use std::time::Duration;

pub const START_LIMIT: Duration = Duration::from_millis(400);
pub const FINISH_LIMIT: Duration = Duration::from_secs(5);
pub const TRIES: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Phase {
    #[default]
    Settled,
    Asked {
        wanted: bool,
        tries: u8,
    },
    Moving {
        wanted: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Fullscreen {
    phase: Phase,
    generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Wait,
    Toggle { generation: u64 },
    Report,
    GiveUp { wanted: bool },
}

impl Fullscreen {
    pub fn moving(self) -> bool {
        matches!(self.phase, Phase::Moving { .. })
    }

    fn begin(self, wanted: bool, tries: u8) -> (Self, Step) {
        let generation = self.generation + 1;
        (
            Self {
                phase: Phase::Asked { wanted, tries },
                generation,
            },
            Step::Toggle { generation },
        )
    }

    fn settled(self) -> Self {
        Self {
            phase: Phase::Settled,
            generation: self.generation + 1,
        }
    }

    pub fn request(self, wanted: bool, fullscreen: bool) -> (Self, Step) {
        let phase = match self.phase {
            Phase::Settled if wanted == fullscreen => return (self, Step::Wait),
            Phase::Settled => return self.begin(wanted, 1),
            Phase::Asked { tries, .. } => Phase::Asked { wanted, tries },
            Phase::Moving { .. } => Phase::Moving { wanted },
        };
        (Self { phase, ..self }, Step::Wait)
    }

    pub fn started(self, target: bool) -> Self {
        let wanted = match self.phase {
            Phase::Asked { wanted, .. } | Phase::Moving { wanted } => wanted,
            Phase::Settled => target,
        };
        Self {
            phase: Phase::Moving { wanted },
            generation: self.generation + 1,
        }
    }

    pub fn finished(self, fullscreen: bool) -> (Self, Step) {
        match self.phase {
            Phase::Asked { wanted, .. } | Phase::Moving { wanted } if wanted != fullscreen => {
                self.begin(wanted, 1)
            }
            _ => (self.settled(), Step::Report),
        }
    }

    pub fn expired(self, generation: u64, fullscreen: bool) -> (Self, Step) {
        if generation != self.generation {
            return (self, Step::Wait);
        }
        match self.phase {
            Phase::Asked { wanted, tries } if wanted != fullscreen && tries < TRIES => {
                self.begin(wanted, tries + 1)
            }
            Phase::Asked { wanted, .. } if wanted != fullscreen => {
                (self.settled(), Step::GiveUp { wanted })
            }
            Phase::Settled => (self, Step::Wait),
            Phase::Asked { .. } | Phase::Moving { .. } => (self.settled(), Step::Report),
        }
    }

    pub fn generation(self) -> u64 {
        self.generation
    }
}
