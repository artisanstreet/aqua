use crate::input::pointer::location;
use crate::looping::emit;
use crate::model::gesture::{magnify, rotate, NativePhase};
use crate::view::AquaView;
use aqua_core::{Gesture, InputEvent};
use aqua_shell::ShellEvent;
use objc2_app_kit::NSEvent;

fn deliver(view: &AquaView, event: &NSEvent, gesture: Gesture) {
    if let NativePhase::Active(phase) = NativePhase::from_bits(event.phase().0) {
        emit(
            view.id(),
            ShellEvent::Input(InputEvent::Gesture {
                at: location(view, event),
                phase,
                gesture,
            }),
        );
    }
}

pub(crate) fn magnified(view: &AquaView, event: &NSEvent) {
    deliver(view, event, magnify(event.magnification()));
}

pub(crate) fn rotated(view: &AquaView, event: &NSEvent) {
    deliver(view, event, rotate(event.rotation()));
}
