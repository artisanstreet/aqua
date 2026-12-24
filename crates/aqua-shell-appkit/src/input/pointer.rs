use crate::looping::emit;
use crate::model::pen::{describe, TabletPoint, Tool};
use crate::view::AquaView;
use aqua_core::{InputEvent, Point, PointerEvent};
use aqua_shell::input::{button, PointerButtonSource};
use aqua_shell::ShellEvent;
use objc2::rc::Retained;
use objc2::Message;
use objc2_app_kit::{NSEvent, NSEventSubtype, NSEventType, NSPointingDeviceType};
use std::cell::Cell;

thread_local! {
    static TOOL: Cell<Tool> = const { Cell::new(Tool::Pen) };
}

pub(crate) fn location(view: &AquaView, event: &NSEvent) -> Point {
    let in_window = match (
        event.window(objc2_foundation::MainThreadMarker::from(view)),
        view.window(),
    ) {
        (None, Some(window)) => window.convertPointFromScreen(event.locationInWindow()),
        _ => event.locationInWindow(),
    };
    let local = view.convertPoint_fromView(in_window, None);
    Point::new(local.x as f32, local.y as f32)
}

fn source(event: &NSEvent) -> PointerButtonSource {
    match event.r#type() {
        NSEventType::LeftMouseDown | NSEventType::LeftMouseUp | NSEventType::LeftMouseDragged => {
            PointerButtonSource::Left
        }
        NSEventType::RightMouseDown
        | NSEventType::RightMouseUp
        | NSEventType::RightMouseDragged => PointerButtonSource::Right,
        _ => match event.buttonNumber() {
            2 => PointerButtonSource::Middle,
            other => PointerButtonSource::X(u16::try_from(other - 2).unwrap_or(u16::MAX)),
        },
    }
}

fn carries_mouse_subtype(event: &NSEvent) -> bool {
    matches!(
        event.r#type(),
        NSEventType::LeftMouseDown
            | NSEventType::LeftMouseUp
            | NSEventType::LeftMouseDragged
            | NSEventType::RightMouseDown
            | NSEventType::RightMouseUp
            | NSEventType::RightMouseDragged
            | NSEventType::OtherMouseDown
            | NSEventType::OtherMouseUp
            | NSEventType::OtherMouseDragged
            | NSEventType::MouseMoved
    )
}

fn tablet_point(event: &NSEvent) -> Option<TabletPoint> {
    let reported = carries_mouse_subtype(event) && event.subtype() == NSEventSubtype::TabletPoint;
    reported.then(|| {
        let tilt = event.tilt();
        TabletPoint {
            pressure: event.pressure(),
            tangential_pressure: event.tangentialPressure(),
            tilt: (tilt.x, tilt.y),
            rotation_degrees: event.rotation(),
        }
    })
}

pub(crate) fn proximity(event: &NSEvent) {
    let tool = match event.pointingDeviceType() {
        NSPointingDeviceType::Cursor => Tool::Puck,
        _ => Tool::Pen,
    };
    TOOL.set(tool);
}

fn pointer(view: &AquaView, event: &NSEvent, buttons: u8) -> PointerEvent {
    let (kind, detail) = describe(TOOL.get(), tablet_point(event));
    PointerEvent {
        contact: 0,
        kind,
        position: location(view, event),
        buttons,
        detail,
    }
}

fn buttons_after(view: &AquaView, change: impl FnOnce(u8) -> u8) -> u8 {
    crate::state::window(view.id(), |window| {
        window.pointer.buttons = change(window.pointer.buttons);
        window.pointer.buttons
    })
    .unwrap_or(0)
}

fn keep_press(view: &AquaView, press: Option<Retained<NSEvent>>) {
    crate::state::window(view.id(), |window| window.pointer.press = press);
}

pub(crate) fn pressed(view: &AquaView, event: &NSEvent) {
    let which = source(event);
    if which == PointerButtonSource::Left && crate::chrome::caption_press(view, event) {
        return;
    }
    let (button, bit) = button(which);
    let buttons = buttons_after(view, |held| held | bit);
    if which == PointerButtonSource::Left {
        keep_press(view, Some(event.retain()));
    }
    emit(
        view.id(),
        ShellEvent::Input(InputEvent::PointerDown(
            pointer(view, event, buttons),
            button,
        )),
    );
}

pub(crate) fn released(view: &AquaView, event: &NSEvent) {
    let which = source(event);
    if which == PointerButtonSource::Left {
        keep_press(view, None);
    }
    let (button, bit) = button(which);
    let held = crate::state::window(view.id(), |window| window.pointer.buttons & bit != 0)
        .unwrap_or(false);
    if !held {
        return;
    }
    let buttons = buttons_after(view, |held| held & !bit);
    emit(
        view.id(),
        ShellEvent::Input(InputEvent::PointerUp(pointer(view, event, buttons), button)),
    );
}

pub(crate) fn moved(view: &AquaView, event: &NSEvent) {
    let (raw, buttons) = crate::state::window(view.id(), |window| {
        (window.raw_mouse, window.pointer.buttons)
    })
    .unwrap_or((false, 0));
    if raw {
        emit(
            view.id(),
            ShellEvent::RawMouse {
                dx: event.deltaX().round() as i32,
                dy: event.deltaY().round() as i32,
            },
        );
    }
    emit(
        view.id(),
        ShellEvent::Input(InputEvent::PointerMove(pointer(view, event, buttons))),
    );
    crate::cursor::apply(view.id());
}

pub(crate) fn entered(view: &AquaView, event: &NSEvent) {
    crate::state::window(view.id(), |window| window.pointer.inside = true);
    emit(view.id(), ShellEvent::PointerEntered);
    let buttons = crate::state::window(view.id(), |window| window.pointer.buttons).unwrap_or(0);
    emit(
        view.id(),
        ShellEvent::Input(InputEvent::PointerMove(pointer(view, event, buttons))),
    );
    crate::cursor::apply(view.id());
}

pub(crate) fn exited(view: &AquaView) {
    crate::state::window(view.id(), |window| window.pointer.inside = false);
    emit(view.id(), ShellEvent::PointerLeft);
    crate::cursor::reset();
}
