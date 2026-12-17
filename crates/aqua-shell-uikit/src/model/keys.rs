use aqua_core::{Key, KeyEvent, Modifiers, NamedKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Command,
    Erase,
    Text,
}

#[must_use]
pub fn modifier_of(usage: isize) -> Option<Modifiers> {
    match usage {
        0xE0 | 0xE4 => Some(Modifiers::CONTROL),
        0xE1 | 0xE5 => Some(Modifiers::SHIFT),
        0xE2 | 0xE6 => Some(Modifiers::ALT),
        0xE3 | 0xE7 => Some(Modifiers::LOGO),
        _ => None,
    }
}

fn named(usage: u32) -> Option<NamedKey> {
    match usage {
        0x28 | 0x58 => Some(NamedKey::Enter),
        0x29 => Some(NamedKey::Escape),
        0x2A => Some(NamedKey::Backspace),
        0x2B => Some(NamedKey::Tab),
        0x3A..=0x45 => Some(NamedKey::Function((usage - 0x39) as u8)),
        0x49 => Some(NamedKey::Insert),
        0x4A => Some(NamedKey::Home),
        0x4B => Some(NamedKey::PageUp),
        0x4C => Some(NamedKey::Delete),
        0x4D => Some(NamedKey::End),
        0x4E => Some(NamedKey::PageDown),
        0x4F => Some(NamedKey::Right),
        0x50 => Some(NamedKey::Left),
        0x51 => Some(NamedKey::Down),
        0x52 => Some(NamedKey::Up),
        0x65 => Some(NamedKey::ContextMenu),
        0x68..=0x73 => Some(NamedKey::Function((usage - 0x5B) as u8)),
        _ => None,
    }
}

#[must_use]
pub fn key(usage: u32, typed: &str) -> Option<Key> {
    named(usage).map(Key::Named).or_else(|| {
        let mut scalars = typed.chars();
        match (scalars.next(), scalars.next()) {
            (Some(only), None) if !only.is_control() => {
                Some(Key::Char(only.to_lowercase().next().unwrap_or(only)))
            }
            _ => None,
        }
    })
}

#[must_use]
pub fn route(event: &KeyEvent) -> Route {
    let chord =
        event.modifiers.contains(Modifiers::LOGO) || event.modifiers.contains(Modifiers::CONTROL);
    match (event.key, chord) {
        (Key::Named(NamedKey::Backspace), false) if !event.modifiers.contains(Modifiers::ALT) => {
            Route::Erase
        }
        (Key::Named(_), _) | (_, true) => Route::Command,
        (Key::Char(_), false) => Route::Text,
    }
}
