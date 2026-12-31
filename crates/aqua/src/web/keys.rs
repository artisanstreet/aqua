use aqua_core::{Key, KeyEvent, Modifiers, NamedKey};
use aqua_ui::scroll_gesture::{Momentum, Overscroll, ScrollPhysics};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyboardPlatform {
    Apple,
    Other,
}

impl KeyboardPlatform {
    pub(crate) fn of(platform: &str) -> Self {
        let apple = ["Mac", "iPhone", "iPad", "iPod"]
            .iter()
            .any(|prefix| platform.starts_with(prefix));
        match apple {
            true => Self::Apple,
            false => Self::Other,
        }
    }

    pub(crate) const fn scroll_physics(self) -> ScrollPhysics {
        match self {
            Self::Apple => ScrollPhysics {
                overscroll: Overscroll::Elastic,
                momentum: Momentum::System,
            },
            Self::Other => ScrollPhysics {
                overscroll: Overscroll::Clamp,
                momentum: Momentum::Synthesized,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct HeldModifiers {
    pub(crate) shift: bool,
    pub(crate) control: bool,
    pub(crate) alt: bool,
    pub(crate) meta: bool,
    pub(crate) alt_graph: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TextDelivery {
    KeyOnly,
    NativeField,
    Insert(String),
}

impl HeldModifiers {
    pub(crate) fn text_delivery(self, text: Option<String>, native_field: bool) -> TextDelivery {
        match text {
            None => TextDelivery::KeyOnly,
            Some(_) if native_field && !self.alt_graph => TextDelivery::NativeField,
            Some(text) => TextDelivery::Insert(text),
        }
    }

    pub(crate) fn modifiers(self) -> Modifiers {
        let (control, alt) = match self.alt_graph {
            true => (false, false),
            false => (self.control, self.alt),
        };
        [
            (self.shift, Modifiers::SHIFT),
            (control, Modifiers::CONTROL),
            (alt, Modifiers::ALT),
            (self.meta, Modifiers::LOGO),
        ]
        .into_iter()
        .filter_map(|(held, flag)| held.then_some(flag))
        .fold(Modifiers::NONE, Modifiers::union)
    }

    fn types_text(self, platform: KeyboardPlatform) -> bool {
        match (self.meta, self.alt_graph, self.control, self.alt, platform) {
            (true, _, _, _, _) => false,
            (false, true, _, _, _) => true,
            (false, false, true, _, _) => false,
            (false, false, false, true, KeyboardPlatform::Apple) => true,
            (false, false, false, true, KeyboardPlatform::Other) => false,
            (false, false, false, false, _) => true,
        }
    }

    fn chords(self) -> bool {
        self.meta || (self.control && !self.alt_graph)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyDirection {
    Down,
    Up,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BrowserKey<'a> {
    pub(crate) key: &'a str,
    pub(crate) code: &'a str,
    pub(crate) held: HeldModifiers,
    pub(crate) repeat: bool,
    pub(crate) composing: bool,
    pub(crate) key_code: u32,
}

impl BrowserKey<'_> {
    pub(crate) fn pastes(&self, platform: KeyboardPlatform) -> bool {
        let primary = match platform {
            KeyboardPlatform::Apple => self.held.meta && !self.held.control,
            KeyboardPlatform::Other => self.held.control && !self.held.meta,
        };
        self.code == "KeyV" && primary && !self.held.alt && !self.held.shift
    }
}

const IME_PROCESS_KEY_CODE: u32 = 229;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum KeyIntent {
    Key {
        event: KeyEvent,
        text: Option<String>,
    },
    Modifier,
    Dead,
    Composing,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum KeyDelivery {
    Down {
        event: KeyEvent,
        text: Option<String>,
    },
    Up(KeyEvent),
    Dead,
    Composing,
    Modifier,
    Unpaired,
}

#[derive(Debug, Default)]
pub(crate) struct Keyboard {
    modifiers: Modifiers,
    pressed: Vec<(String, Key)>,
}

impl Keyboard {
    pub(crate) fn modifiers_changed(&mut self, next: Modifiers) -> Option<Modifiers> {
        (self.modifiers != next).then(|| {
            self.modifiers = next;
            next
        })
    }

    pub(crate) fn release_all(&mut self) -> (Option<Modifiers>, Vec<KeyEvent>) {
        let released = std::mem::take(&mut self.pressed)
            .into_iter()
            .map(|(_, key)| KeyEvent {
                key,
                modifiers: Modifiers::NONE,
                repeat: false,
            })
            .collect();
        (self.modifiers_changed(Modifiers::NONE), released)
    }

    pub(crate) fn deliver(
        &mut self,
        direction: KeyDirection,
        browser: &BrowserKey<'_>,
        platform: KeyboardPlatform,
    ) -> KeyDelivery {
        match (direction, classify(browser, platform)) {
            (_, KeyIntent::Modifier) => KeyDelivery::Modifier,
            (KeyDirection::Down, KeyIntent::Dead) => KeyDelivery::Dead,
            (KeyDirection::Down, KeyIntent::Composing) => KeyDelivery::Composing,
            (KeyDirection::Down, KeyIntent::Key { event, text }) => {
                self.pressed.retain(|(code, _)| code != browser.code);
                self.pressed.push((browser.code.to_owned(), event.key));
                KeyDelivery::Down { event, text }
            }
            (KeyDirection::Up, KeyIntent::Key { .. } | KeyIntent::Dead | KeyIntent::Composing) => {
                match self
                    .pressed
                    .iter()
                    .position(|(code, _)| code == browser.code)
                {
                    Some(index) => {
                        let (_, key) = self.pressed.remove(index);
                        KeyDelivery::Up(KeyEvent {
                            key,
                            modifiers: browser.held.modifiers(),
                            repeat: false,
                        })
                    }
                    None => KeyDelivery::Unpaired,
                }
            }
        }
    }
}

fn is_modifier_key(key: &str) -> bool {
    matches!(
        key,
        "Shift"
            | "Control"
            | "Alt"
            | "AltGraph"
            | "Meta"
            | "OS"
            | "Super"
            | "Hyper"
            | "Fn"
            | "FnLock"
            | "CapsLock"
            | "NumLock"
            | "ScrollLock"
            | "Symbol"
            | "SymbolLock"
    )
}

fn named(key: &str) -> Option<NamedKey> {
    Some(match key {
        "Enter" => NamedKey::Enter,
        "Tab" => NamedKey::Tab,
        "Backspace" => NamedKey::Backspace,
        "Delete" => NamedKey::Delete,
        "Insert" => NamedKey::Insert,
        "Escape" => NamedKey::Escape,
        "ArrowLeft" => NamedKey::Left,
        "ArrowRight" => NamedKey::Right,
        "ArrowUp" => NamedKey::Up,
        "ArrowDown" => NamedKey::Down,
        "Home" => NamedKey::Home,
        "End" => NamedKey::End,
        "PageUp" => NamedKey::PageUp,
        "PageDown" => NamedKey::PageDown,
        "ContextMenu" => NamedKey::ContextMenu,
        other => other
            .strip_prefix('F')
            .and_then(|number| number.parse::<u8>().ok())
            .filter(|number| (1..=24).contains(number))
            .map(NamedKey::Function)?,
    })
}

fn single_char(key: &str) -> Option<char> {
    let mut chars = key.chars();
    chars
        .next()
        .filter(|first| !first.is_control() && chars.next().is_none())
}

fn physical_char(code: &str, shifted: bool) -> Option<char> {
    let letter = code
        .strip_prefix("Key")
        .and_then(single_char)
        .filter(char::is_ascii_uppercase)
        .map(|upper| match shifted {
            true => upper,
            false => upper.to_ascii_lowercase(),
        });
    let digit = code
        .strip_prefix("Digit")
        .and_then(single_char)
        .filter(char::is_ascii_digit);
    letter.or(digit)
}

fn typed(key: &str) -> Option<String> {
    let printable = key.chars().count() == 1 || !key.chars().any(char::is_alphanumeric);
    (!key.is_empty() && printable && !key.chars().any(char::is_control)).then(|| key.to_owned())
}

pub(crate) fn classify(browser: &BrowserKey<'_>, platform: KeyboardPlatform) -> KeyIntent {
    if browser.key == "Process"
        || browser.key_code == IME_PROCESS_KEY_CODE
        || (browser.composing && !browser.held.chords())
    {
        return KeyIntent::Composing;
    }
    if is_modifier_key(browser.key) {
        return KeyIntent::Modifier;
    }
    if browser.key == "Dead" {
        return KeyIntent::Dead;
    }
    let modifiers = browser.held.modifiers();
    let event = |key| KeyEvent {
        key,
        modifiers,
        repeat: browser.repeat,
    };
    if let Some(named) = named(browser.key) {
        return KeyIntent::Key {
            event: event(Key::Named(named)),
            text: None,
        };
    }
    let logical = single_char(browser.key);
    let key = match (logical, browser.held.chords()) {
        (Some(ch), true) if !ch.is_ascii() => {
            physical_char(browser.code, browser.held.shift).map_or(Key::Char(ch), Key::Char)
        }
        (Some(ch), _) => Key::Char(ch),
        (None, _) => Key::Named(NamedKey::Unidentified),
    };
    let text = typed(browser.key).filter(|_| browser.held.types_text(platform));
    KeyIntent::Key {
        event: event(key),
        text,
    }
}
