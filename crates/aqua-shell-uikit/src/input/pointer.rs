use aqua_core::{
    InputEvent, Point, PointerDetail, PointerEvent, PointerKind, ScrollDelta, ScrollPhase,
    ScrollSource,
};
use aqua_shell::ShellEvent;
use aqua_shell_apple::looping::emit;
use objc2_core_foundation::CGPoint;
use objc2_ui_kit::{UIGestureRecognizerState, UIHoverGestureRecognizer, UIPanGestureRecognizer};

use crate::view::AquaView;

fn point(at: CGPoint) -> Point {
    Point::new(at.x as f32, at.y as f32)
}

pub(crate) fn hovered(view: &AquaView, recognizer: &UIHoverGestureRecognizer) {
    let event = match recognizer.state() {
        UIGestureRecognizerState::Began | UIGestureRecognizerState::Changed => {
            ShellEvent::Input(InputEvent::PointerMove(PointerEvent {
                contact: 0,
                kind: PointerKind::Mouse,
                position: point(recognizer.locationInView(Some(view))),
                buttons: 0,
                detail: PointerDetail::NOT_REPORTED,
            }))
        }
        _ => ShellEvent::PointerLeft,
    };
    emit(view.id(), event);
}

pub(crate) fn scrolled(view: &AquaView, recognizer: &UIPanGestureRecognizer) {
    let moved = recognizer.translationInView(Some(view));
    recognizer.setTranslation_inView(CGPoint::new(0.0, 0.0), Some(view));
    if moved.x == 0.0 && moved.y == 0.0 {
        return;
    }
    emit(
        view.id(),
        ShellEvent::Input(InputEvent::Scroll {
            at: point(recognizer.locationInView(Some(view))),
            delta: ScrollDelta::Pixels {
                x: -moved.x as f32,
                y: -moved.y as f32,
            },
            phase: ScrollPhase::NotReported,
            source: ScrollSource::Fingers,
        }),
    );
}
