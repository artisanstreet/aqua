use super::pointer::Part;
use aqua_core::{
    InputEvent, Point, PointerButton, PointerDetail, PointerEvent, PointerKind, Pressure, Reading,
    TangentialPressure, Tilt, Twist,
};
use aqua_protocol::WindowId;

#[cfg(test)]
#[path = "../../tests/unit/pen.rs"]
mod tests;

const FULL_PRESSURE: f32 = 65535.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Target {
    pub window: WindowId,
    pub part: Part,
    pub serial: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Press {
    Tip,
    LowerButton,
    UpperButton,
}

impl Press {
    pub(super) fn button(self) -> PointerButton {
        match self {
            Press::Tip => PointerButton::Primary,
            Press::LowerButton => PointerButton::Secondary,
            Press::UpperButton => PointerButton::Middle,
        }
    }

    fn bit(self) -> u8 {
        match self {
            Press::Tip => 1,
            Press::LowerButton => 2,
            Press::UpperButton => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Change {
    Near(Target),
    Away,
    At(f64, f64),
    Pressure(u32),
    Tilt(f64, f64),
    Rotation(f64),
    Slider(i32),
    Down { press: Press, serial: u32 },
    Up(Press),
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Hover {
    target: Target,
    at: (f64, f64),
    detail: PointerDetail,
    buttons: u8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Step {
    pub target: Target,
    pub at: (f64, f64),
    pub action: Action,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Action {
    Entered,
    Moved(PointerEvent),
    Down {
        event: PointerEvent,
        press: Press,
        serial: u32,
    },
    Up {
        event: PointerEvent,
        press: Press,
    },
    Left {
        pressed: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Pen {
    pub kind: PointerKind,
    pub contact: u64,
    hover: Option<Hover>,
    pending: Vec<Change>,
}

impl Pen {
    pub(super) fn new(contact: u64) -> Pen {
        Pen {
            kind: PointerKind::Pen,
            contact,
            hover: None,
            pending: Vec::new(),
        }
    }

    pub(super) fn window(&self) -> Option<WindowId> {
        self.hover.map(|hover| hover.target.window)
    }

    pub(super) fn forget(&mut self) {
        self.hover = None;
        self.pending.clear();
    }

    pub(super) fn note(&mut self, change: Change) {
        self.pending.push(change);
    }

    fn event(&self, hover: Hover) -> PointerEvent {
        PointerEvent {
            contact: self.contact,
            kind: self.kind,
            position: Point::new(hover.at.0 as f32, hover.at.1 as f32),
            buttons: hover.buttons,
            detail: hover.detail,
        }
    }

    pub(super) fn frame(&mut self) -> Vec<Step> {
        let pending = std::mem::take(&mut self.pending);
        let entered = pending.iter().find_map(|change| match change {
            Change::Near(target) => Some(*target),
            _ => None,
        });
        let mut steps = Vec::new();
        if let Some(target) = entered {
            self.hover = Some(Hover {
                target,
                at: (0.0, 0.0),
                detail: PointerDetail::NOT_REPORTED,
                buttons: 0,
            });
        }
        let Some(mut hover) = self.hover else {
            return steps;
        };
        let before = hover;
        for change in &pending {
            let detail = &mut hover.detail;
            match *change {
                Change::At(x, y) => hover.at = (x, y),
                Change::Pressure(raw) => {
                    detail.pressure = Reading::from(Pressure::new(raw as f32 / FULL_PRESSURE));
                }
                Change::Tilt(x, y) => {
                    detail.tilt = Reading::from(Tilt::new(x as f32, y as f32));
                }
                Change::Rotation(degrees) => {
                    detail.twist = Reading::from(Twist::new(degrees as f32));
                }
                Change::Slider(raw) => {
                    detail.tangential_pressure =
                        Reading::from(TangentialPressure::new(raw as f32 / FULL_PRESSURE));
                }
                Change::Near(_) | Change::Away | Change::Down { .. } | Change::Up(_) => {}
            }
        }
        let step = |hover: Hover, action| Step {
            target: hover.target,
            at: hover.at,
            action,
        };
        if entered.is_some() {
            steps.push(step(hover, Action::Entered));
        }
        if entered.is_some() || hover != before {
            steps.push(step(hover, Action::Moved(self.event(hover))));
        }
        for change in &pending {
            match *change {
                Change::Down { press, serial } => {
                    hover.buttons |= press.bit();
                    let event = self.event(hover);
                    steps.push(step(
                        hover,
                        Action::Down {
                            event,
                            press,
                            serial,
                        },
                    ));
                }
                Change::Up(press) if hover.buttons & press.bit() != 0 => {
                    hover.buttons &= !press.bit();
                    let event = self.event(hover);
                    steps.push(step(hover, Action::Up { event, press }));
                }
                _ => {}
            }
        }
        self.hover = match pending.contains(&Change::Away) {
            true => {
                steps.push(step(
                    hover,
                    Action::Left {
                        pressed: hover.buttons != 0,
                    },
                ));
                None
            }
            false => Some(hover),
        };
        steps
    }
}

pub(super) fn input(action: Action) -> Option<InputEvent> {
    match action {
        Action::Moved(event) => Some(InputEvent::PointerMove(event)),
        Action::Down { event, press, .. } => Some(InputEvent::PointerDown(event, press.button())),
        Action::Up { event, press } => Some(InputEvent::PointerUp(event, press.button())),
        Action::Entered | Action::Left { .. } => None,
    }
}
