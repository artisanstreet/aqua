use std::collections::VecDeque;
use std::time::Duration;

use aqua_core::{
    InputEvent, Point, PointerButton, PointerEvent, PointerKind, ScrollDelta, ScrollPhase,
    TextExit, TouchTarget,
};
use aqua_protocol::Instant;

const SLOP: f32 = 8.0;
const PRESS_DELAY: Duration = Duration::from_millis(120);
const HOLD_DELAY: Duration = Duration::from_millis(500);
const FLING_STEP: Duration = Duration::from_nanos(8_333_333);
const VELOCITY_WINDOW: Duration = Duration::from_millis(80);
const RELEASE_STILLNESS: Duration = Duration::from_millis(50);
const FLING_START: f32 = 50.0;
const FLING_END: f32 = 12.0;
const MAX_VELOCITY: f32 = 8000.0;
const DECAY_PER_MILLI: f32 = 0.998;
const SELECTING_CONTACT: u64 = 0;
const DOUBLE_TAP: Duration = Duration::from_millis(400);
const DOUBLE_TAP_REACH: f32 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    Horizontal,
    Vertical,
}

impl Axis {
    fn of(from: Point, to: Point) -> Axis {
        match (to.x - from.x).abs() > (to.y - from.y).abs() {
            true => Axis::Horizontal,
            false => Axis::Vertical,
        }
    }

    fn along(self, point: Point) -> f32 {
        match self {
            Axis::Horizontal => point.x,
            Axis::Vertical => point.y,
        }
    }

    fn scroll(self, at: Point, distance: f32) -> InputEvent {
        InputEvent::Scroll {
            at,
            source: aqua_core::ScrollSource::Touch,
            delta: match self {
                Axis::Horizontal => ScrollDelta::Pixels {
                    x: distance,
                    y: 0.0,
                },
                Axis::Vertical => ScrollDelta::Pixels {
                    x: 0.0,
                    y: distance,
                },
            },
            phase: ScrollPhase::NotReported,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Track {
    samples: VecDeque<(Instant, f32)>,
}

impl Track {
    fn push(&mut self, at: Instant, value: f32) {
        self.samples.push_back((at, value));
        while self
            .samples
            .front()
            .is_some_and(|(first, _)| at.saturating_duration_since(*first) > VELOCITY_WINDOW)
            && self.samples.len() > 2
        {
            self.samples.pop_front();
        }
    }

    fn velocity(&self, released: Instant) -> f32 {
        let (Some((first, from)), Some((last, to))) = (self.samples.front(), self.samples.back())
        else {
            return 0.0;
        };
        let elapsed = last.saturating_duration_since(*first).as_secs_f32();
        let still = released.saturating_duration_since(*last) > RELEASE_STILLNESS;
        match still || elapsed <= f32::EPSILON {
            true => 0.0,
            false => ((to - from) / elapsed).clamp(-MAX_VELOCITY, MAX_VELOCITY),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    Withheld,
    Delivered,
    Swallowed,
}

#[derive(Clone, Debug, Default, PartialEq)]
enum Phase {
    #[default]
    Idle,
    Pressed {
        down: PointerEvent,
        since: Instant,
        press: Press,
        target: TouchTarget,
    },
    Dragging {
        contact: u64,
    },
    TransformDrag {
        pointer: PointerEvent,
    },
    Pinching(Pinch),
    Contacts(Vec<u64>),
    Panning {
        contact: u64,
        origin: Point,
        axis: Axis,
        last: f32,
        track: Track,
    },
    Held {
        contact: u64,
    },
    Selecting {
        contact: u64,
    },
    Flinging {
        at: Point,
        axis: Axis,
        velocity: f32,
        last: Instant,
    },
}

#[derive(Debug, Default)]
pub struct TouchGestures {
    phase: Phase,
    exit: Option<TextExit>,
    text_tap: Option<(Instant, Point)>,
    edit_menu: Option<Point>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Pinch {
    fingers: [PointerEvent; 2],
    anchor: Point,
}

impl Pinch {
    fn middle(self) -> Point {
        let [a, b] = self.fingers.map(|finger| finger.position);
        Point::new(a.x.midpoint(b.x), a.y.midpoint(b.y))
    }

    fn distance(self) -> f32 {
        let [a, b] = self.fingers.map(|finger| finger.position);
        (a.x - b.x).hypot(a.y - b.y).max(1.0)
    }

    fn magnify(self, phase: aqua_core::Phase, ratio: f32) -> InputEvent {
        InputEvent::Gesture {
            at: self.anchor,
            phase,
            gesture: aqua_core::Gesture::Magnify { ratio },
        }
    }

    fn update(&mut self, pointer: PointerEvent) -> Vec<InputEvent> {
        let previous = *self;
        let Some(index) = self
            .fingers
            .iter()
            .position(|p| p.contact == pointer.contact)
        else {
            return Vec::new();
        };
        self.fingers[index] = pointer;
        let centre = self.middle();
        let from = previous.middle();
        vec![
            self.magnify(
                aqua_core::Phase::Changed,
                self.distance() / previous.distance(),
            ),
            InputEvent::Gesture {
                at: self.anchor,
                phase: aqua_core::Phase::Changed,
                gesture: aqua_core::Gesture::Swipe {
                    fingers: 2,
                    x: centre.x - from.x,
                    y: centre.y - from.y,
                },
            },
        ]
    }

    fn remaining(self, contact: u64) -> Option<u64> {
        let [a, b] = self.fingers.map(|p| p.contact);
        if contact == a {
            Some(b)
        } else if contact == b {
            Some(a)
        } else {
            None
        }
    }
}

fn secondary_click(down: PointerEvent) -> [InputEvent; 2] {
    let pressed = PointerEvent {
        kind: PointerKind::Mouse,
        contact: 0,
        ..down
    };
    [
        InputEvent::PointerDown(pressed, PointerButton::Secondary),
        InputEvent::PointerUp(
            PointerEvent {
                buttons: 0,
                ..pressed
            },
            PointerButton::Secondary,
        ),
    ]
}

fn selecting(pointer: PointerEvent, buttons: u8) -> PointerEvent {
    PointerEvent {
        kind: PointerKind::Mouse,
        contact: SELECTING_CONTACT,
        buttons,
        ..pointer
    }
}

fn word_selection(down: PointerEvent) -> [InputEvent; 3] {
    let press = InputEvent::PointerDown(selecting(down, 1), PointerButton::Primary);
    let lift = InputEvent::PointerUp(selecting(down, 0), PointerButton::Primary);
    [press.clone(), lift, press]
}

fn without(mut contacts: Vec<u64>, lifted: u64) -> Phase {
    contacts.retain(|contact| *contact != lifted);
    match contacts.is_empty() {
        true => Phase::Idle,
        false => Phase::Contacts(contacts),
    }
}

fn moved_past_slop(from: Point, to: Point) -> bool {
    (to.x - from.x).hypot(to.y - from.y) > SLOP
}

impl TouchGestures {
    pub fn take_text_exit(&mut self) -> Option<TextExit> {
        self.exit.take()
    }

    pub fn take_edit_menu(&mut self) -> Option<Point> {
        self.edit_menu.take()
    }

    fn tapped(&mut self, at: Point, now: Instant, target: TouchTarget) {
        let previous = self.text_tap.take();
        if target != TouchTarget::Text {
            return;
        }
        let again = previous.is_some_and(|(time, place)| {
            now.saturating_duration_since(time) <= DOUBLE_TAP
                && (at.x - place.x).hypot(at.y - place.y) <= DOUBLE_TAP_REACH
        });
        match again {
            true => self.edit_menu = Some(at),
            false => self.text_tap = Some((now, at)),
        }
    }

    pub fn wants(event: &InputEvent) -> bool {
        matches!(
            event,
            InputEvent::PointerDown(pointer, _)
            | InputEvent::PointerUp(pointer, _)
            | InputEvent::PointerMove(pointer)
                if pointer.kind == PointerKind::Touch
        ) || matches!(event, InputEvent::PointerCancel { .. })
    }

    pub fn input(
        &mut self,
        event: &InputEvent,
        now: Instant,
        target_at: impl FnOnce(Point) -> TouchTarget,
    ) -> Vec<InputEvent> {
        match event {
            InputEvent::PointerDown(down, _) => self.press(*down, now, target_at),
            InputEvent::PointerMove(pointer) => self.drag(pointer, event, now),
            InputEvent::PointerUp(pointer, _) => self.release(pointer, event, now),
            InputEvent::PointerCancel { contact } => self.cancel(*contact, event),
            _ => vec![event.clone()],
        }
    }

    fn press(
        &mut self,
        down: PointerEvent,
        now: Instant,
        target_at: impl FnOnce(Point) -> TouchTarget,
    ) -> Vec<InputEvent> {
        match std::mem::take(&mut self.phase) {
            Phase::Contacts(mut down_now) => {
                down_now.push(down.contact);
                self.phase = Phase::Contacts(down_now);
                vec![InputEvent::PointerDown(down, PointerButton::Primary)]
            }
            Phase::Idle => match target_at(down.position) {
                TouchTarget::Contacts => {
                    self.phase = Phase::Contacts(vec![down.contact]);
                    vec![InputEvent::PointerDown(down, PointerButton::Primary)]
                }
                TouchTarget::Drag => {
                    self.phase = Phase::Dragging {
                        contact: down.contact,
                    };
                    vec![InputEvent::PointerDown(down, PointerButton::Primary)]
                }
                target @ (TouchTarget::Scroll
                | TouchTarget::Text
                | TouchTarget::HorizontalDrag
                | TouchTarget::Transform) => {
                    self.phase = Phase::Pressed {
                        down,
                        since: now,
                        press: Press::Withheld,
                        target,
                    };
                    Vec::new()
                }
            },
            Phase::Flinging { .. } => {
                self.phase = Phase::Pressed {
                    down,
                    since: now,
                    press: Press::Swallowed,
                    target: TouchTarget::Scroll,
                };
                Vec::new()
            }
            Phase::Pressed {
                down: first,
                target: TouchTarget::Transform,
                press,
                ..
            } if first.contact != down.contact => self.pinch(first, down, press),
            Phase::TransformDrag { pointer: first } if first.contact != down.contact => {
                self.pinch(first, down, Press::Delivered)
            }
            busy => {
                self.phase = busy;
                Vec::new()
            }
        }
    }

    fn pinch(
        &mut self,
        first: PointerEvent,
        second: PointerEvent,
        press: Press,
    ) -> Vec<InputEvent> {
        let pinch = Pinch {
            fingers: [first, second],
            anchor: first.position,
        };
        self.phase = Phase::Pinching(pinch);
        (press == Press::Delivered)
            .then_some(InputEvent::PointerCancel {
                contact: first.contact,
            })
            .into_iter()
            .chain([pinch.magnify(aqua_core::Phase::Began, 1.0)])
            .collect()
    }

    fn end_pinch(&mut self, pinch: Pinch, lifted: u64, phase: aqua_core::Phase) -> Vec<InputEvent> {
        if let Some(contact) = pinch.remaining(lifted) {
            self.phase = Phase::Held { contact };
            vec![pinch.magnify(phase, 1.0)]
        } else {
            self.phase = Phase::Pinching(pinch);
            Vec::new()
        }
    }

    fn drag(
        &mut self,
        pointer: &PointerEvent,
        event: &InputEvent,
        now: Instant,
    ) -> Vec<InputEvent> {
        match &mut self.phase {
            Phase::Dragging { contact } if *contact == pointer.contact => vec![event.clone()],
            Phase::Pinching(pinch) => pinch.update(*pointer),
            Phase::TransformDrag { pointer: current } if current.contact == pointer.contact => {
                *current = *pointer;
                vec![event.clone()]
            }
            Phase::Pressed {
                down,
                press,
                target,
                ..
            } if down.contact == pointer.contact
                && moved_past_slop(down.position, pointer.position) =>
            {
                let origin = down.position;
                let axis = Axis::of(origin, pointer.position);
                if *target == TouchTarget::Transform
                    || (*target == TouchTarget::HorizontalDrag && axis == Axis::Horizontal)
                {
                    let start = (*press == Press::Withheld)
                        .then_some(InputEvent::PointerDown(*down, PointerButton::Primary));
                    self.phase = if *target == TouchTarget::Transform {
                        Phase::TransformDrag { pointer: *pointer }
                    } else {
                        Phase::Dragging {
                            contact: pointer.contact,
                        }
                    };
                    return start.into_iter().chain([event.clone()]).collect();
                }
                let cancelled = (*press == Press::Delivered).then_some(InputEvent::PointerCancel {
                    contact: pointer.contact,
                });
                if axis == Axis::Vertical && pointer.position.y > origin.y {
                    self.exit = Some(TextExit::PulledDown(origin));
                }
                let last = axis.along(pointer.position);
                let mut track = Track::default();
                track.push(now, last);
                self.phase = Phase::Panning {
                    contact: pointer.contact,
                    origin,
                    axis,
                    last,
                    track,
                };
                cancelled.into_iter().collect()
            }
            Phase::Panning {
                contact,
                origin,
                axis,
                last,
                track,
            } if *contact == pointer.contact => {
                let position = axis.along(pointer.position);
                let distance = *last - position;
                *last = position;
                track.push(now, position);
                match distance == 0.0 {
                    true => Vec::new(),
                    false => vec![axis.scroll(*origin, distance)],
                }
            }
            Phase::Selecting { contact } if *contact == pointer.contact => {
                vec![InputEvent::PointerMove(selecting(*pointer, 1))]
            }
            Phase::Contacts(down) if down.contains(&pointer.contact) => vec![event.clone()],
            Phase::Idle
            | Phase::Contacts(_)
            | Phase::Pressed { .. }
            | Phase::TransformDrag { .. }
            | Phase::Dragging { .. }
            | Phase::Panning { .. }
            | Phase::Held { .. }
            | Phase::Selecting { .. }
            | Phase::Flinging { .. } => Vec::new(),
        }
    }

    fn release(
        &mut self,
        pointer: &PointerEvent,
        event: &InputEvent,
        now: Instant,
    ) -> Vec<InputEvent> {
        match std::mem::take(&mut self.phase) {
            Phase::Pinching(pinch) => {
                self.end_pinch(pinch, pointer.contact, aqua_core::Phase::Ended)
            }
            Phase::TransformDrag { pointer: current } if current.contact == pointer.contact => {
                vec![event.clone()]
            }
            Phase::Dragging { contact } if contact == pointer.contact => vec![event.clone()],
            Phase::Contacts(down) if down.contains(&pointer.contact) => {
                self.phase = without(down, pointer.contact);
                vec![event.clone()]
            }
            Phase::Pressed {
                down,
                press,
                target,
                ..
            } if down.contact == pointer.contact => {
                self.tapped(pointer.position, now, target);
                self.exit = Some(TextExit::Tapped(pointer.position));
                match press {
                    Press::Withheld => vec![
                        InputEvent::PointerDown(down, PointerButton::Primary),
                        event.clone(),
                    ],
                    Press::Delivered => vec![event.clone()],
                    Press::Swallowed => Vec::new(),
                }
            }
            Phase::Panning {
                contact,
                origin,
                axis,
                track,
                ..
            } if contact == pointer.contact => {
                let velocity = -track.velocity(now);
                if velocity.abs() >= FLING_START {
                    self.phase = Phase::Flinging {
                        at: origin,
                        axis,
                        velocity,
                        last: now,
                    };
                }
                Vec::new()
            }
            Phase::Held { contact } if contact == pointer.contact => Vec::new(),
            Phase::Selecting { contact } if contact == pointer.contact => {
                self.edit_menu = Some(pointer.position);
                vec![InputEvent::PointerUp(
                    selecting(*pointer, 0),
                    PointerButton::Primary,
                )]
            }
            other => {
                self.phase = other;
                Vec::new()
            }
        }
    }

    fn cancel(&mut self, cancelled: u64, event: &InputEvent) -> Vec<InputEvent> {
        match std::mem::take(&mut self.phase) {
            Phase::Pinching(pinch) => self.end_pinch(pinch, cancelled, aqua_core::Phase::Cancelled),
            Phase::TransformDrag { pointer: current } if current.contact == cancelled => {
                vec![event.clone()]
            }
            Phase::Dragging { contact } if contact == cancelled => vec![event.clone()],
            Phase::Contacts(down) if down.contains(&cancelled) => {
                self.phase = without(down, cancelled);
                vec![event.clone()]
            }
            Phase::Pressed { down, press, .. } if down.contact == cancelled => match press {
                Press::Delivered => vec![event.clone()],
                Press::Withheld | Press::Swallowed => Vec::new(),
            },
            Phase::Selecting { contact } if contact == cancelled => {
                vec![InputEvent::PointerCancel {
                    contact: SELECTING_CONTACT,
                }]
            }
            Phase::Panning { contact, .. } | Phase::Held { contact } if contact == cancelled => {
                Vec::new()
            }
            other => {
                self.phase = other;
                vec![event.clone()]
            }
        }
    }

    pub fn interrupt(&mut self) -> Vec<InputEvent> {
        match std::mem::take(&mut self.phase) {
            Phase::Pinching(pinch) => vec![pinch.magnify(aqua_core::Phase::Cancelled, 1.0)],
            Phase::TransformDrag {
                pointer: PointerEvent { contact, .. },
            }
            | Phase::Dragging { contact }
            | Phase::Pressed {
                down: PointerEvent { contact, .. },
                press: Press::Delivered,
                ..
            } => vec![InputEvent::PointerCancel { contact }],
            Phase::Selecting { .. } => vec![InputEvent::PointerCancel {
                contact: SELECTING_CONTACT,
            }],
            Phase::Contacts(down) => down
                .into_iter()
                .map(|contact| InputEvent::PointerCancel { contact })
                .collect(),
            Phase::Idle
            | Phase::Pressed { .. }
            | Phase::Panning { .. }
            | Phase::Held { .. }
            | Phase::Flinging { .. } => Vec::new(),
        }
    }

    pub fn advance(&mut self, now: Instant) -> Vec<InputEvent> {
        if self.deadline().is_none_or(|deadline| now < deadline) {
            return Vec::new();
        }
        match std::mem::take(&mut self.phase) {
            Phase::Pressed {
                down,
                since,
                press: Press::Withheld,
                target,
            } => {
                self.phase = Phase::Pressed {
                    down,
                    since,
                    press: Press::Delivered,
                    target,
                };
                vec![InputEvent::PointerDown(down, PointerButton::Primary)]
            }
            Phase::Pressed { down, target, .. } => {
                let contact = down.contact;
                self.phase = match target {
                    TouchTarget::Text => Phase::Selecting { contact },
                    TouchTarget::Scroll
                    | TouchTarget::HorizontalDrag
                    | TouchTarget::Transform
                    | TouchTarget::Drag
                    | TouchTarget::Contacts => Phase::Held { contact },
                };
                let cancel = InputEvent::PointerCancel {
                    contact: down.contact,
                };
                std::iter::once(cancel)
                    .chain(match target {
                        TouchTarget::Text => word_selection(down).to_vec(),
                        TouchTarget::Scroll
                        | TouchTarget::HorizontalDrag
                        | TouchTarget::Transform
                        | TouchTarget::Drag
                        | TouchTarget::Contacts => secondary_click(down).to_vec(),
                    })
                    .collect()
            }
            Phase::Flinging {
                at,
                axis,
                velocity,
                last,
            } => {
                let millis = now.saturating_duration_since(last).as_secs_f32() * 1000.0;
                let slowed = velocity * DECAY_PER_MILLI.powf(millis);
                let distance = (slowed - velocity) / (DECAY_PER_MILLI.ln() * 1000.0);
                if slowed.abs() > FLING_END {
                    self.phase = Phase::Flinging {
                        at,
                        axis,
                        velocity: slowed,
                        last: now,
                    };
                }
                vec![axis.scroll(at, distance)]
            }
            other => {
                self.phase = other;
                Vec::new()
            }
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        match &self.phase {
            Phase::Pressed { since, press, .. } => match press {
                Press::Withheld => Some(*since + PRESS_DELAY),
                Press::Delivered => Some(*since + HOLD_DELAY),
                Press::Swallowed => None,
            },
            Phase::Flinging { last, .. } => Some(*last + FLING_STEP),
            Phase::Idle
            | Phase::Contacts(_)
            | Phase::Pinching(_)
            | Phase::TransformDrag { .. }
            | Phase::Dragging { .. }
            | Phase::Panning { .. }
            | Phase::Held { .. }
            | Phase::Selecting { .. } => None,
        }
    }
}
