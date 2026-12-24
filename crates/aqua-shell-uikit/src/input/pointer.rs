use std::time::Duration;

use aqua_core::{
    Gesture, InputEvent, Phase, Point, PointerDetail, PointerEvent, PointerKind, ScrollDelta,
    ScrollPhase, ScrollSource,
};
use aqua_shell::ShellEvent;
use aqua_shell_apple::looping::emit;
use objc2::rc::Retained;
use objc2::sel;
use objc2_core_foundation::CGPoint;
use objc2_foundation::{NSRunLoop, NSRunLoopCommonModes};
use objc2_quartz_core::CADisplayLink;
use objc2_ui_kit::{
    UIGestureRecognizerState, UIHoverGestureRecognizer, UIPanGestureRecognizer,
    UIPinchGestureRecognizer, UIRotationGestureRecognizer,
};

use crate::model::coast::{Coast, Step};
use crate::view::AquaView;

pub(crate) struct Coasting {
    link: Retained<CADisplayLink>,
    coast: Coast,
    elapsed: f64,
    drawn_until: Option<f64>,
    at: Point,
}

fn point(at: CGPoint) -> Point {
    Point::new(at.x as f32, at.y as f32)
}

fn phase(state: UIGestureRecognizerState) -> Option<Phase> {
    match state {
        UIGestureRecognizerState::Began => Some(Phase::Began),
        UIGestureRecognizerState::Changed => Some(Phase::Changed),
        UIGestureRecognizerState::Ended => Some(Phase::Ended),
        UIGestureRecognizerState::Cancelled => Some(Phase::Cancelled),
        _ => None,
    }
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

fn scroll(view: &AquaView, at: Point, dx: f64, dy: f64, phase: ScrollPhase) {
    let delta = ScrollDelta::Pixels {
        x: -dx as f32,
        y: -dy as f32,
    };
    let between = matches!(
        phase,
        ScrollPhase::NotReported
            | ScrollPhase::Contact(Phase::Changed)
            | ScrollPhase::Momentum(Phase::Changed)
    );
    if between && delta.is_zero() {
        return;
    }
    emit(
        view.id(),
        ShellEvent::Input(InputEvent::Scroll {
            at,
            delta,
            phase,
            source: match phase {
                ScrollPhase::NotReported => ScrollSource::Wheel,
                ScrollPhase::Contact(_) | ScrollPhase::Momentum(_) => ScrollSource::Fingers,
            },
        }),
    );
}

fn taken_translation(view: &AquaView, recognizer: &UIPanGestureRecognizer) -> CGPoint {
    let moved = recognizer.translationInView(Some(view));
    recognizer.setTranslation_inView(CGPoint::new(0.0, 0.0), Some(view));
    moved
}

pub(crate) fn wheeled(view: &AquaView, recognizer: &UIPanGestureRecognizer) {
    stop_coasting(view);
    let moved = taken_translation(view, recognizer);
    let at = point(recognizer.locationInView(Some(view)));
    scroll(view, at, moved.x, moved.y, ScrollPhase::NotReported);
}

pub(crate) fn scrolled(view: &AquaView, recognizer: &UIPanGestureRecognizer) {
    let Some(phase) = phase(recognizer.state()) else {
        return;
    };
    if phase == Phase::Began {
        stop_coasting(view);
    }
    let moved = taken_translation(view, recognizer);
    let at = point(recognizer.locationInView(Some(view)));
    scroll(view, at, moved.x, moved.y, ScrollPhase::Contact(phase));
    if phase == Phase::Ended {
        let velocity = recognizer.velocityInView(Some(view));
        if let Some(coast) = Coast::from_velocity(velocity.x, velocity.y) {
            start_coasting(view, at, coast);
        }
    }
}

fn start_coasting(view: &AquaView, at: Point, coast: Coast) {
    scroll(view, at, 0.0, 0.0, ScrollPhase::Momentum(Phase::Began));
    let link = unsafe { CADisplayLink::displayLinkWithTarget_selector(view, sel!(coasted:)) };
    crate::window::pace(view.id(), &link);
    unsafe { link.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes) };
    view.coasting().replace(Some(Coasting {
        link,
        coast,
        elapsed: 0.0,
        drawn_until: None,
        at,
    }));
}

pub(crate) fn stop_coasting(view: &AquaView) {
    if let Some(coasting) = view.coasting().take() {
        coasting.link.invalidate();
        scroll(
            view,
            coasting.at,
            0.0,
            0.0,
            ScrollPhase::Momentum(Phase::Cancelled),
        );
    }
}

pub(crate) fn coasted(view: &AquaView, link: &CADisplayLink) {
    let advanced = view.coasting().borrow_mut().as_mut().map(|coasting| {
        let target = link.targetTimestamp();
        let since = coasting.drawn_until.replace(target);
        coasting.elapsed += since.map_or(link.duration(), |since| (target - since).max(0.0));
        (
            coasting.at,
            coasting
                .coast
                .advance(Duration::from_secs_f64(coasting.elapsed)),
        )
    });
    match advanced {
        Some((at, Step::Moving { dx, dy })) => {
            scroll(view, at, dx, dy, ScrollPhase::Momentum(Phase::Changed));
        }
        Some((at, Step::Settled { dx, dy })) => {
            link.invalidate();
            view.coasting().replace(None);
            scroll(view, at, dx, dy, ScrollPhase::Momentum(Phase::Ended));
        }
        None => link.invalidate(),
    }
}

fn gesture(view: &AquaView, at: CGPoint, state: UIGestureRecognizerState, gesture: Gesture) {
    if let Some(phase) = phase(state) {
        emit(
            view.id(),
            ShellEvent::Input(InputEvent::Gesture {
                at: point(at),
                phase,
                gesture,
            }),
        );
    }
}

pub(crate) fn pinched(view: &AquaView, recognizer: &UIPinchGestureRecognizer) {
    let ratio = recognizer.scale() as f32;
    recognizer.setScale(1.0);
    gesture(
        view,
        recognizer.locationInView(Some(view)),
        recognizer.state(),
        Gesture::Magnify { ratio },
    );
}

pub(crate) fn rotated(view: &AquaView, recognizer: &UIRotationGestureRecognizer) {
    let clockwise_radians = recognizer.rotation() as f32;
    recognizer.setRotation(0.0);
    gesture(
        view,
        recognizer.locationInView(Some(view)),
        recognizer.state(),
        Gesture::Rotate { clockwise_radians },
    );
}
