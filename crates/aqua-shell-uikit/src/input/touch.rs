use aqua_core::{InputEvent, Point, PointerButton, PointerDetail, PointerEvent, PointerKind};
use aqua_shell::ShellEvent;
use aqua_shell_apple::looping::emit;
use objc2_foundation::NSSet;
use objc2_ui_kit::{UIEvent, UITouch, UITouchType};

use crate::view::AquaView;

fn contact(touch: &UITouch) -> u64 {
    std::ptr::from_ref(touch).addr() as u64
}

fn pointer(view: &AquaView, touch: &UITouch, buttons: u8) -> PointerEvent {
    let at = touch.preciseLocationInView(Some(view));
    let kind = match touch.r#type() {
        UITouchType::Pencil => PointerKind::Pen,
        UITouchType::IndirectPointer => PointerKind::Mouse,
        _ => PointerKind::Touch,
    };
    PointerEvent {
        contact: match kind {
            PointerKind::Mouse => 0,
            PointerKind::Touch | PointerKind::Pen => contact(touch),
        },
        kind,
        position: Point::new(at.x as f32, at.y as f32),
        buttons,
        detail: PointerDetail::NOT_REPORTED,
    }
}

fn each(view: &AquaView, touches: &NSSet<UITouch>, event: impl Fn(&UITouch) -> InputEvent) {
    for touch in touches {
        emit(view.id(), ShellEvent::Input(event(&touch)));
    }
}

pub(crate) fn began(view: &AquaView, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
    let on_screen: Vec<u64> = event
        .and_then(UIEvent::allTouches)
        .map(|all| all.iter().map(|touch| contact(&touch)).collect())
        .unwrap_or_default();
    for contact in view.contacts().replace(on_screen) {
        let lifted = !view.contacts().borrow().contains(&contact);
        let reused = touches.iter().any(|touch| self::contact(&touch) == contact);
        if lifted || reused {
            emit(
                view.id(),
                ShellEvent::Input(InputEvent::PointerCancel { contact }),
            );
        }
    }
    each(view, touches, |touch| {
        InputEvent::PointerDown(pointer(view, touch, 1), PointerButton::Primary)
    });
}

fn lifted(view: &AquaView, touches: &NSSet<UITouch>) {
    view.contacts()
        .borrow_mut()
        .retain(|held| touches.iter().all(|touch| contact(&touch) != *held));
}

pub(crate) fn moved(view: &AquaView, touches: &NSSet<UITouch>) {
    each(view, touches, |touch| {
        InputEvent::PointerMove(pointer(view, touch, 1))
    });
}

pub(crate) fn ended(view: &AquaView, touches: &NSSet<UITouch>) {
    lifted(view, touches);
    each(view, touches, |touch| {
        InputEvent::PointerUp(pointer(view, touch, 0), PointerButton::Primary)
    });
}

pub(crate) fn cancelled(view: &AquaView, touches: &NSSet<UITouch>) {
    lifted(view, touches);
    each(view, touches, |touch| InputEvent::PointerCancel {
        contact: pointer(view, touch, 0).contact,
    });
}
