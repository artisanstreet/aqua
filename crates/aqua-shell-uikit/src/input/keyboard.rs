use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
use aqua_protocol::WindowId;
use aqua_shell::ShellEvent;
use aqua_shell_apple::looping::emit;
use objc2::rc::Retained;
use objc2_foundation::NSSet;
use objc2_ui_kit::{UIKey, UIKeyModifierFlags, UIPress};

use crate::model::keys::{self, Route};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Typing {
    App,
    TextSystem,
}

fn modifiers(flags: UIKeyModifierFlags) -> Modifiers {
    [
        (UIKeyModifierFlags::Shift, Modifiers::SHIFT),
        (UIKeyModifierFlags::Control, Modifiers::CONTROL),
        (UIKeyModifierFlags::Alternate, Modifiers::ALT),
        (UIKeyModifierFlags::Command, Modifiers::LOGO),
    ]
    .into_iter()
    .filter(|(flag, _)| flags.contains(*flag))
    .fold(Modifiers::NONE, |held, (_, modifier)| held.union(modifier))
}

fn key_event(key: &UIKey) -> Option<KeyEvent> {
    let usage = u32::try_from(key.keyCode().0).ok()?;
    let typed = key.charactersIgnoringModifiers().to_string();
    Some(KeyEvent {
        key: keys::key(usage, &typed)?,
        modifiers: modifiers(key.modifierFlags()),
        repeat: false,
    })
}

fn input(id: WindowId, event: InputEvent) {
    emit(id, ShellEvent::Input(event));
}

pub(crate) fn tap(id: WindowId, key: NamedKey) {
    let event = KeyEvent {
        key: Key::Named(key),
        modifiers: Modifiers::NONE,
        repeat: false,
    };
    input(id, InputEvent::KeyDown(event));
    input(id, InputEvent::KeyUp(event));
}

pub(crate) fn shortcut(id: WindowId, letter: char) {
    let event = KeyEvent {
        key: Key::Char(letter),
        modifiers: Modifiers::LOGO,
        repeat: false,
    };
    input(id, InputEvent::KeyDown(event));
    input(id, InputEvent::KeyUp(event));
}

pub(crate) fn began(
    id: WindowId,
    presses: &NSSet<UIPress>,
    typing: Typing,
) -> Retained<NSSet<UIPress>> {
    let mut unclaimed = Vec::new();
    for press in presses {
        let Some(key) = press.key(crate::window::marker()) else {
            unclaimed.push(press);
            continue;
        };
        input(
            id,
            InputEvent::ModifiersChanged(modifiers(key.modifierFlags())),
        );
        let Some(event) = key_event(&key) else {
            continue;
        };
        match (keys::route(&event), typing) {
            (Route::Command, Typing::TextSystem)
                if event.key == Key::Char('a') && event.modifiers == Modifiers::LOGO =>
            {
                crate::window::select_text(id);
            }
            (Route::Command, _) => input(id, InputEvent::KeyDown(event)),
            (Route::Text, Typing::App) => {
                input(id, InputEvent::KeyDown(event));
                let text = key.characters().to_string();
                if !text.is_empty() && !text.chars().any(char::is_control) {
                    input(id, InputEvent::TextInput { text });
                }
            }
            (Route::Text, Typing::TextSystem) => {
                input(id, InputEvent::KeyDown(event));
                unclaimed.push(press);
            }
            (Route::Erase, Typing::App) => input(id, InputEvent::KeyDown(event)),
            (Route::Erase, Typing::TextSystem) => unclaimed.push(press),
        }
    }
    NSSet::from_retained_slice(&unclaimed)
}

pub(crate) fn ended(id: WindowId, presses: &NSSet<UIPress>) -> Retained<NSSet<UIPress>> {
    let mut unclaimed = Vec::new();
    for press in presses {
        if let Some(key) = press.key(crate::window::marker()) {
            if let Some(event) = key_event(&key) {
                input(id, InputEvent::KeyUp(event));
            }
            let released = keys::modifier_of(key.keyCode().0);
            input(
                id,
                InputEvent::ModifiersChanged(match released {
                    Some(_) => Modifiers::NONE,
                    None => modifiers(key.modifierFlags()),
                }),
            );
        }
        unclaimed.push(press);
    }
    NSSet::from_retained_slice(&unclaimed)
}
