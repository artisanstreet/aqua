use super::pointer::{Focus, Part};
use crate::looping::emit;
use crate::state::Shell;
use aqua_core::{Gesture, InputEvent, Phase, Point};
use aqua_shell::ShellEvent;
use wayland_client::protocol::wl_pointer::WlPointer;
use wayland_client::{delegate_noop, Connection, Dispatch, QueueHandle};
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gesture_pinch_v1::{
    self, ZwpPointerGesturePinchV1,
};
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gesture_swipe_v1::{
    self, ZwpPointerGestureSwipeV1,
};
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gestures_v1::ZwpPointerGesturesV1;

#[cfg(test)]
#[path = "../../tests/unit/gesture.rs"]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) enum Track {
    #[default]
    Idle,
    Pinching {
        focus: Focus,
        scale: f64,
    },
    Swiping {
        focus: Focus,
        fingers: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Signal {
    PinchBegan,
    PinchMoved { scale: f64, clockwise_degrees: f64 },
    SwipeBegan { fingers: u32 },
    SwipeMoved { x: f64, y: f64 },
    Ended,
    Cancelled,
}

fn magnify(ratio: f64) -> Gesture {
    Gesture::Magnify {
        ratio: ratio as f32,
    }
}

fn rotate(clockwise_degrees: f64) -> Gesture {
    Gesture::Rotate {
        clockwise_radians: clockwise_degrees.to_radians() as f32,
    }
}

fn swipe(fingers: u32, x: f64, y: f64) -> Gesture {
    Gesture::Swipe {
        fingers,
        x: x as f32,
        y: y as f32,
    }
}

impl Track {
    pub(super) fn focus(self) -> Option<Focus> {
        match self {
            Track::Idle => None,
            Track::Pinching { focus, .. } | Track::Swiping { focus, .. } => Some(focus),
        }
    }

    pub(super) fn advance(
        self,
        pointer: Option<Focus>,
        signal: Signal,
    ) -> (Track, Vec<(Phase, Gesture)>) {
        let finished = |phase| match self {
            Track::Idle => Vec::new(),
            Track::Pinching { .. } => vec![(phase, magnify(1.0)), (phase, rotate(0.0))],
            Track::Swiping { fingers, .. } => vec![(phase, swipe(fingers, 0.0, 0.0))],
        };
        match (signal, self, pointer) {
            (Signal::PinchBegan, _, Some(focus)) => (
                Track::Pinching { focus, scale: 1.0 },
                vec![(Phase::Began, magnify(1.0)), (Phase::Began, rotate(0.0))],
            ),
            (Signal::SwipeBegan { fingers }, _, Some(focus)) => (
                Track::Swiping { focus, fingers },
                vec![(Phase::Began, swipe(fingers, 0.0, 0.0))],
            ),
            (
                Signal::PinchMoved {
                    scale,
                    clockwise_degrees,
                },
                Track::Pinching {
                    focus,
                    scale: before,
                },
                _,
            ) if scale > 0.0 => {
                let moved = [
                    (scale != before).then(|| magnify(scale / before)),
                    (clockwise_degrees != 0.0).then(|| rotate(clockwise_degrees)),
                ];
                (
                    Track::Pinching { focus, scale },
                    moved
                        .into_iter()
                        .flatten()
                        .map(|gesture| (Phase::Changed, gesture))
                        .collect(),
                )
            }
            (Signal::SwipeMoved { x, y }, Track::Swiping { fingers, .. }, _) => {
                (self, vec![(Phase::Changed, swipe(fingers, x, y))])
            }
            (Signal::Ended, ..) => (Track::Idle, finished(Phase::Ended)),
            (Signal::Cancelled, ..) => (Track::Idle, finished(Phase::Cancelled)),
            _ => (self, Vec::new()),
        }
    }
}

pub(crate) struct Gestures {
    pinch: ZwpPointerGesturePinchV1,
    swipe: ZwpPointerGestureSwipeV1,
    track: Track,
}

impl Gestures {
    pub(super) fn new(
        manager: &ZwpPointerGesturesV1,
        pointer: &WlPointer,
        qh: &QueueHandle<Shell>,
    ) -> Gestures {
        Gestures {
            pinch: manager.get_pinch_gesture(pointer, qh, ()),
            swipe: manager.get_swipe_gesture(pointer, qh, ()),
            track: Track::Idle,
        }
    }

    pub(super) fn forget(&mut self, window: aqua_protocol::WindowId) {
        if self
            .track
            .focus()
            .is_some_and(|focus| focus.window == window)
        {
            self.track = Track::Idle;
        }
    }
}

impl Drop for Gestures {
    fn drop(&mut self) {
        self.pinch.destroy();
        self.swipe.destroy();
    }
}

fn signal(shell: &mut Shell, signal: Signal) {
    let Some(pointer) = shell.seat.pointer.as_mut() else {
        return;
    };
    let focus = pointer.focus.filter(|focus| focus.part == Part::Content);
    let Some(gestures) = pointer.gestures.as_mut() else {
        return;
    };
    let before = gestures.track;
    let (after, events) = before.advance(focus, signal);
    gestures.track = after;
    let Some(focus) = after.focus().or(before.focus()) else {
        return;
    };
    for (phase, gesture) in events {
        emit(
            focus.window,
            ShellEvent::Input(InputEvent::Gesture {
                at: Point::new(focus.at.0 as f32, focus.at.1 as f32),
                phase,
                gesture,
            }),
        );
    }
}

fn finish(cancelled: i32) -> Signal {
    match cancelled {
        0 => Signal::Ended,
        _ => Signal::Cancelled,
    }
}

pub(super) fn attach(shell: &mut Shell, qh: &QueueHandle<Shell>) {
    if let (Some(manager), Some(pointer)) = (&shell.globals.gestures, shell.seat.pointer.as_mut())
        && pointer.gestures.is_none()
    {
        pointer.gestures = Some(Gestures::new(manager, &pointer.proxy, qh));
    }
}

impl Dispatch<ZwpPointerGesturePinchV1, ()> for Shell {
    fn event(
        state: &mut Self,
        _: &ZwpPointerGesturePinchV1,
        event: zwp_pointer_gesture_pinch_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_pointer_gesture_pinch_v1::Event::Begin { .. } => signal(state, Signal::PinchBegan),
            zwp_pointer_gesture_pinch_v1::Event::Update {
                scale, rotation, ..
            } => signal(
                state,
                Signal::PinchMoved {
                    scale,
                    clockwise_degrees: rotation,
                },
            ),
            zwp_pointer_gesture_pinch_v1::Event::End { cancelled, .. } => {
                signal(state, finish(cancelled));
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpPointerGestureSwipeV1, ()> for Shell {
    fn event(
        state: &mut Self,
        _: &ZwpPointerGestureSwipeV1,
        event: zwp_pointer_gesture_swipe_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_pointer_gesture_swipe_v1::Event::Begin { fingers, .. } => {
                signal(state, Signal::SwipeBegan { fingers });
            }
            zwp_pointer_gesture_swipe_v1::Event::Update { dx, dy, .. } => {
                signal(state, Signal::SwipeMoved { x: dx, y: dy });
            }
            zwp_pointer_gesture_swipe_v1::Event::End { cancelled, .. } => {
                signal(state, finish(cancelled));
            }
            _ => {}
        }
    }
}

delegate_noop!(Shell: ZwpPointerGesturesV1);
