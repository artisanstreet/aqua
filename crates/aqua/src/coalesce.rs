use aqua_core::{InputEvent, Point, PointerEvent, ScrollDelta, ScrollPhase};
use aqua_protocol::AquaWindowId;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Coalescible {
    Scroll {
        at: Point,
        delta: ScrollDelta,
        phase: ScrollPhase,
    },
    Move(PointerEvent),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Held {
    pub window: AquaWindowId,
    pub input: Coalescible,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Merge {
    Merged(Held),
    Split(Held, Held),
}

impl Coalescible {
    pub fn classify(input: &InputEvent) -> Option<Self> {
        match input {
            InputEvent::Scroll { at, delta, phase } => Some(Self::Scroll {
                at: *at,
                delta: *delta,
                phase: *phase,
            }),
            InputEvent::PointerMove(event) => Some(Self::Move(*event)),
            _ => None,
        }
    }

    pub fn into_input(self) -> InputEvent {
        match self {
            Self::Scroll { at, delta, phase } => InputEvent::Scroll { at, delta, phase },
            Self::Move(event) => InputEvent::PointerMove(event),
        }
    }
}

pub fn merge(held: Held, next: Held) -> Merge {
    let input = match (held.input, next.input) {
        _ if held.window != next.window => None,
        (
            Coalescible::Scroll {
                delta: first,
                phase: held_phase,
                ..
            },
            Coalescible::Scroll { at, delta, phase },
        ) if held_phase.coalesces_with(phase) => first
            .combined(delta)
            .map(|delta| Coalescible::Scroll { at, delta, phase }),
        (Coalescible::Move(first), Coalescible::Move(second))
            if first.contact == second.contact
                && first.kind == second.kind
                && first.buttons == second.buttons =>
        {
            Some(Coalescible::Move(second))
        }
        _ => None,
    };
    match input {
        Some(input) => Merge::Merged(Held {
            window: next.window,
            input,
        }),
        None => Merge::Split(held, next),
    }
}
