use aqua_core::{
    ContactSize, InputEvent, Point, PointerButton, PointerDetail, PointerEvent, PointerKind, Twist,
};
use aqua_shell::ShellEvent;
use aqua_shell_apple::looping::emit;
use objc2::sel;
use objc2_foundation::{NSObjectProtocol, NSSet};
use objc2_ui_kit::{UIEvent, UIEventButtonMask, UITouch, UITouchType};

use crate::model::pen;
use crate::view::AquaView;

fn contact(touch: &UITouch) -> u64 {
    std::ptr::from_ref(touch).addr() as u64
}

fn detail(view: &AquaView, touch: &UITouch, kind: PointerKind) -> PointerDetail {
    let pressure = pen::pressure(touch.force(), touch.maximumPossibleForce()).into();
    match kind {
        PointerKind::Mouse => PointerDetail::NOT_REPORTED,
        PointerKind::Touch => {
            let across = (touch.majorRadius() * 2.0) as f32;
            PointerDetail {
                pressure,
                contact_size: ContactSize::new(across, across).into(),
                ..PointerDetail::NOT_REPORTED
            }
        }
        PointerKind::Pen => PointerDetail {
            pressure,
            tilt: pen::tilt(touch.altitudeAngle(), touch.azimuthAngleInView(Some(view))).into(),
            twist: touch
                .respondsToSelector(sel!(rollAngle))
                .then(|| Twist::new(touch.rollAngle().to_degrees() as f32))
                .flatten()
                .into(),
            ..PointerDetail::NOT_REPORTED
        },
    }
}

fn held_bit(button: PointerButton) -> u8 {
    match button {
        PointerButton::Secondary => 2,
        PointerButton::Primary | PointerButton::Middle | PointerButton::Extra(_) => 1,
    }
}

fn button_of(view: &AquaView, touch: &UITouch) -> PointerButton {
    match touch.r#type() {
        UITouchType::IndirectPointer => view.pressed_button().get(),
        _ => PointerButton::Primary,
    }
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
        detail: detail(view, touch, kind),
    }
}

fn each(view: &AquaView, touches: &NSSet<UITouch>, event: impl Fn(&UITouch) -> InputEvent) {
    for touch in touches {
        emit(view.id(), ShellEvent::Input(event(&touch)));
    }
}

pub(crate) fn began(view: &AquaView, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
    crate::input::pointer::stop_coasting(view);
    let secondary =
        event.is_some_and(|event| event.buttonMask().contains(UIEventButtonMask::Secondary));
    view.pressed_button().set(match secondary {
        true => PointerButton::Secondary,
        false => PointerButton::Primary,
    });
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
        let button = button_of(view, touch);
        InputEvent::PointerDown(pointer(view, touch, held_bit(button)), button)
    });
}

fn lifted(view: &AquaView, touches: &NSSet<UITouch>) {
    view.contacts()
        .borrow_mut()
        .retain(|held| touches.iter().all(|touch| contact(&touch) != *held));
}

pub(crate) fn moved(view: &AquaView, touches: &NSSet<UITouch>) {
    each(view, touches, |touch| {
        let button = button_of(view, touch);
        InputEvent::PointerMove(pointer(view, touch, held_bit(button)))
    });
}

pub(crate) fn ended(view: &AquaView, touches: &NSSet<UITouch>) {
    lifted(view, touches);
    each(view, touches, |touch| {
        InputEvent::PointerUp(pointer(view, touch, 0), button_of(view, touch))
    });
}

pub(crate) fn cancelled(view: &AquaView, touches: &NSSet<UITouch>) {
    lifted(view, touches);
    each(view, touches, |touch| InputEvent::PointerCancel {
        contact: pointer(view, touch, 0).contact,
    });
}
