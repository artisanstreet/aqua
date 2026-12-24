use aqua_core::{ImeEvent, InputEvent, Key, Modifiers, NamedKey, ScrollDelta};

#[cfg(windows)]
mod dead;
#[cfg(windows)]
pub(crate) use dead::finish_key;
#[cfg(windows)]
pub use dead::with_dead_keys;

pub use aqua_shell::input::{
    button, control_free, is_shortcut, modifiers, PointerButtonSource, WHEEL_NOTCH,
};

pub const WHEEL_PAGESCROLL: u32 = u32::MAX;
pub const DEFAULT_WHEEL_STEP: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WheelAxis {
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WheelDevice {
    Wheel,
    Touchpad,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WheelStep {
    Lines(u32),
    Page,
}

impl WheelStep {
    pub fn from_setting(setting: u32) -> Self {
        match setting {
            WHEEL_PAGESCROLL => WheelStep::Page,
            lines => WheelStep::Lines(lines),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WheelMessage {
    pub axis: WheelAxis,
    pub device: WheelDevice,
    pub raw_delta: i16,
    pub step: WheelStep,
    pub page: f32,
}

pub fn wheel_scroll(message: &WheelMessage) -> ScrollDelta {
    let turned = f32::from(message.raw_delta) / WHEEL_NOTCH;
    let towards = match message.axis {
        WheelAxis::Vertical => -turned,
        WheelAxis::Horizontal => turned,
    };
    let along = |amount: f32| match message.axis {
        WheelAxis::Vertical => (0.0, amount),
        WheelAxis::Horizontal => (amount, 0.0),
    };
    match message.step {
        WheelStep::Page => {
            let (x, y) = along(towards * message.page);
            ScrollDelta::Pixels { x, y }
        }
        WheelStep::Lines(lines) => {
            let notches = towards * lines as f32 / DEFAULT_WHEEL_STEP as f32;
            match message.device == WheelDevice::Wheel && notches.fract() == 0.0 {
                true => {
                    let (x, y) = along(notches);
                    ScrollDelta::Lines { x, y }
                }
                false => {
                    let (x, y) = along(notches * ScrollDelta::NOTCH_PIXELS);
                    ScrollDelta::Pixels { x, y }
                }
            }
        }
    }
}

pub fn named_key(vk: u16) -> Option<NamedKey> {
    match vk {
        0x1B => Some(NamedKey::Escape),
        0x0D => Some(NamedKey::Enter),
        0x09 => Some(NamedKey::Tab),
        0x08 => Some(NamedKey::Backspace),
        0x2E => Some(NamedKey::Delete),
        0x2D => Some(NamedKey::Insert),
        0x5D => Some(NamedKey::ContextMenu),
        0x25 => Some(NamedKey::Left),
        0x27 => Some(NamedKey::Right),
        0x26 => Some(NamedKey::Up),
        0x28 => Some(NamedKey::Down),
        0x24 => Some(NamedKey::Home),
        0x23 => Some(NamedKey::End),
        0x21 => Some(NamedKey::PageUp),
        0x22 => Some(NamedKey::PageDown),
        0x70..=0x87 => Some(NamedKey::Function((vk - 0x6F) as u8)),
        _ => None,
    }
}

pub fn is_modifier_key(vk: u16) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

pub fn resolve_key(vk: u16, character: Option<char>) -> Key {
    match (named_key(vk), character) {
        (Some(named), _) => Key::Named(named),
        (None, Some(c)) if !c.is_control() => Key::Char(c),
        (None, _) if vk == 0x20 => Key::Char(' '),
        (None, _) => Key::Named(NamedKey::Unidentified),
    }
}

pub const WM_CUT: u32 = 0x0300;
pub const WM_COPY: u32 = 0x0301;
pub const WM_PASTE: u32 = 0x0302;

pub fn clipboard_shortcut(message: u32) -> Option<aqua_core::KeyEvent> {
    let letter = match message {
        WM_CUT => 'x',
        WM_COPY => 'c',
        WM_PASTE => 'v',
        _ => return None,
    };
    Some(aqua_core::KeyEvent {
        key: Key::Char(letter),
        modifiers: Modifiers::CONTROL,
        repeat: false,
    })
}

const SC_KEYMENU: usize = 0xF100;
const SYSTEM_COMMAND_BITS: usize = 0xFFF0;

pub fn is_bare_menu_key(command: usize, mnemonic: isize) -> bool {
    command & SYSTEM_COMMAND_BITS == SC_KEYMENU && mnemonic == 0
}

pub fn wheel_delta(wparam: usize) -> i16 {
    ((wparam >> 16) & 0xFFFF) as u16 as i16
}

pub fn point_from_lparam(lparam: isize) -> (i32, i32) {
    (
        i32::from((lparam & 0xFFFF) as u16 as i16),
        i32::from(((lparam >> 16) & 0xFFFF) as u16 as i16),
    )
}

pub fn belongs_to_the_system(virtual_key: u32, alt: bool, control: bool) -> bool {
    match virtual_key {
        0x5B | 0x5C | 0x2C => true,
        0x09 => alt,
        0x1B => alt || control,
        _ => false,
    }
}

pub fn is_repeat(lparam: isize) -> bool {
    lparam & (1 << 30) != 0
}

#[derive(Debug, Default)]
pub struct Utf16Assembler {
    pending_high: Option<u16>,
    accent: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndKey {
    Commit,
    Cancel,
}

#[derive(Debug, PartialEq)]
pub enum KeyResponse {
    Forward,
    Reset,
    End(ImeEvent),
}

impl Utf16Assembler {
    pub fn push(&mut self, unit: u16) -> Option<String> {
        match (self.pending_high.take(), unit) {
            (_, 0xD800..=0xDBFF) => {
                self.pending_high = Some(unit);
                None
            }
            (Some(high), 0xDC00..=0xDFFF) => Some(
                String::from_utf16(&[high, unit])
                    .expect("invariant: a matched UTF-16 surrogate pair encodes one scalar"),
            ),
            (_, unit) => char::from_u32(u32::from(unit))
                .filter(|value| !value.is_control())
                .map(|value| value.to_string()),
        }
    }

    pub fn dead_key(&mut self, unit: u16) -> Vec<InputEvent> {
        let mut events = Vec::new();
        if let Some(marked) = self.push(unit) {
            if self.accent.replace(marked.clone()).is_none() {
                events.push(InputEvent::Ime(ImeEvent::Start));
            }
            let end = marked.len();
            events.push(InputEvent::Ime(ImeEvent::Update {
                marked,
                cursor: Some((end, end)),
                clauses: Vec::new(),
            }));
        }
        events
    }

    pub fn has_dead_key(&self) -> bool {
        self.accent.is_some()
    }

    pub fn character(&mut self, unit: u16) -> Option<InputEvent> {
        let text = self.push(unit)?;
        Some(match self.accent.take() {
            Some(_) => InputEvent::Ime(ImeEvent::Commit { text }),
            None => InputEvent::TextInput { text },
        })
    }

    pub fn finish(&mut self, end: EndKey) -> Option<ImeEvent> {
        self.pending_high = None;
        let text = self.accent.take()?;
        Some(match end {
            EndKey::Commit => ImeEvent::Commit { text },
            EndKey::Cancel => ImeEvent::Cancel,
        })
    }

    pub fn command(&mut self, command: &aqua_protocol::ImeCommand) -> KeyResponse {
        use aqua_protocol::ImeCommand;
        match command {
            ImeCommand::Enable(_) | ImeCommand::Disable => match self.finish(EndKey::Cancel) {
                Some(_) => KeyResponse::Reset,
                None => KeyResponse::Forward,
            },
            ImeCommand::CommitComposition => self
                .finish(EndKey::Commit)
                .map_or(KeyResponse::Forward, KeyResponse::End),
            ImeCommand::CancelComposition => self
                .finish(EndKey::Cancel)
                .map_or(KeyResponse::Forward, KeyResponse::End),
            ImeCommand::Update(_) | ImeCommand::Reconvert => KeyResponse::Forward,
        }
    }
}
