use aqua_core::{Key, KeyEvent, Modifiers, NamedKey};

#[path = "../../src/web/keys.rs"]
#[allow(dead_code)]
mod keys;

use keys::{
    BrowserKey, HeldModifiers, KeyDelivery, KeyDirection, Keyboard, KeyboardPlatform, TextDelivery,
};

fn key<'a>(key: &'a str, code: &'a str, held: HeldModifiers) -> BrowserKey<'a> {
    BrowserKey {
        key,
        code,
        held,
        repeat: false,
        composing: false,
        key_code: 0,
    }
}

fn down(
    keyboard: &mut Keyboard,
    browser: &BrowserKey<'_>,
    platform: KeyboardPlatform,
) -> KeyDelivery {
    keyboard.deliver(KeyDirection::Down, browser, platform)
}

#[test]
fn altgr_and_option_characters_are_typed_without_reporting_a_shortcut() {
    let mut keyboard = Keyboard::default();
    let altgr = HeldModifiers {
        control: true,
        alt: true,
        alt_graph: true,
        ..HeldModifiers::default()
    };
    assert_eq!(
        down(
            &mut keyboard,
            &key("@", "KeyQ", altgr),
            KeyboardPlatform::Other
        ),
        KeyDelivery::Down {
            event: KeyEvent {
                key: Key::Char('@'),
                modifiers: Modifiers::NONE,
                repeat: false,
            },
            text: Some("@".to_owned()),
        }
    );
    let option = HeldModifiers {
        alt: true,
        ..HeldModifiers::default()
    };
    assert_eq!(
        down(
            &mut keyboard,
            &key("å", "KeyA", option),
            KeyboardPlatform::Apple
        ),
        KeyDelivery::Down {
            event: KeyEvent {
                key: Key::Char('å'),
                modifiers: Modifiers::ALT,
                repeat: false,
            },
            text: Some("å".to_owned()),
        }
    );
}

#[test]
fn chords_type_nothing_unless_altgr_or_mac_option_produced_the_character() {
    let mut keyboard = Keyboard::default();
    let text_of = |keyboard: &mut Keyboard, held, platform| match down(
        keyboard,
        &key("a", "KeyA", held),
        platform,
    ) {
        KeyDelivery::Down { text, .. } => text,
        other => panic!("expected a key press, got {other:?}"),
    };
    let control_alt = HeldModifiers {
        control: true,
        alt: true,
        ..HeldModifiers::default()
    };
    let alt = HeldModifiers {
        alt: true,
        ..HeldModifiers::default()
    };
    let meta = HeldModifiers {
        meta: true,
        ..HeldModifiers::default()
    };
    assert_eq!(
        text_of(&mut keyboard, control_alt, KeyboardPlatform::Other),
        None
    );
    assert_eq!(text_of(&mut keyboard, alt, KeyboardPlatform::Other), None);
    assert_eq!(text_of(&mut keyboard, meta, KeyboardPlatform::Apple), None);
    assert_eq!(
        text_of(
            &mut keyboard,
            HeldModifiers::default(),
            KeyboardPlatform::Other
        ),
        Some("a".to_owned())
    );
}

#[test]
fn shortcuts_on_non_latin_layouts_use_the_physical_key() {
    let mut keyboard = Keyboard::default();
    let control = HeldModifiers {
        control: true,
        ..HeldModifiers::default()
    };
    let shifted = HeldModifiers {
        shift: true,
        ..control
    };
    let pressed = |keyboard: &mut Keyboard, browser| match down(
        keyboard,
        &browser,
        KeyboardPlatform::Other,
    ) {
        KeyDelivery::Down { event, .. } => event.key,
        other => panic!("expected a key press, got {other:?}"),
    };
    assert_eq!(
        pressed(&mut keyboard, key("с", "KeyC", control)),
        Key::Char('c')
    );
    assert_eq!(
        pressed(&mut keyboard, key("С", "KeyC", shifted)),
        Key::Char('C')
    );
    assert_eq!(
        pressed(&mut keyboard, key("j", "KeyC", control)),
        Key::Char('j')
    );
    assert_eq!(
        pressed(&mut keyboard, key("с", "KeyC", HeldModifiers::default())),
        Key::Char('с')
    );
}

#[test]
fn composition_keys_are_left_to_the_input_method_but_keys_pressed_before_still_release() {
    let mut keyboard = Keyboard::default();
    let platform = KeyboardPlatform::Other;
    let shift = HeldModifiers {
        shift: true,
        ..HeldModifiers::default()
    };
    assert!(matches!(
        down(&mut keyboard, &key("A", "KeyA", shift), platform),
        KeyDelivery::Down { .. }
    ));
    let process = BrowserKey {
        key_code: 229,
        ..key("Process", "KeyK", HeldModifiers::default())
    };
    assert_eq!(
        down(&mut keyboard, &process, platform),
        KeyDelivery::Composing
    );
    let safari_commit = BrowserKey {
        key_code: 229,
        ..key("Enter", "Enter", HeldModifiers::default())
    };
    assert_eq!(
        down(&mut keyboard, &safari_commit, platform),
        KeyDelivery::Composing
    );
    let composing_release = BrowserKey {
        composing: true,
        ..key("a", "KeyA", HeldModifiers::default())
    };
    assert_eq!(
        keyboard.deliver(KeyDirection::Up, &composing_release, platform),
        KeyDelivery::Up(KeyEvent {
            key: Key::Char('A'),
            modifiers: Modifiers::NONE,
            repeat: false,
        })
    );
    assert_eq!(
        keyboard.deliver(KeyDirection::Up, &process, platform),
        KeyDelivery::Unpaired
    );
}

#[test]
fn dead_and_modifier_keys_never_reach_the_app_as_presses() {
    let mut keyboard = Keyboard::default();
    let platform = KeyboardPlatform::Apple;
    assert_eq!(
        down(
            &mut keyboard,
            &key("Dead", "Quote", HeldModifiers::default()),
            platform
        ),
        KeyDelivery::Dead
    );
    assert_eq!(
        keyboard.deliver(
            KeyDirection::Up,
            &key("Dead", "Quote", HeldModifiers::default()),
            platform
        ),
        KeyDelivery::Unpaired
    );
    let shift = HeldModifiers {
        shift: true,
        ..HeldModifiers::default()
    };
    assert_eq!(
        down(&mut keyboard, &key("Shift", "ShiftLeft", shift), platform),
        KeyDelivery::Modifier
    );
    assert_eq!(
        keyboard.modifiers_changed(shift.modifiers()),
        Some(Modifiers::SHIFT)
    );
    assert_eq!(keyboard.modifiers_changed(shift.modifiers()), None);
}

#[test]
fn leaving_the_page_releases_every_held_key_and_modifier() {
    let mut keyboard = Keyboard::default();
    let platform = KeyboardPlatform::Other;
    let control = HeldModifiers {
        control: true,
        ..HeldModifiers::default()
    };
    keyboard.modifiers_changed(control.modifiers());
    down(&mut keyboard, &key("s", "KeyS", control), platform);
    down(
        &mut keyboard,
        &key("ArrowDown", "ArrowDown", control),
        platform,
    );
    let (modifiers, released) = keyboard.release_all();
    assert_eq!(modifiers, Some(Modifiers::NONE));
    assert_eq!(
        released.iter().map(|event| event.key).collect::<Vec<_>>(),
        vec![Key::Char('s'), Key::Named(NamedKey::Down)]
    );
    assert_eq!(keyboard.release_all(), (None, Vec::new()));
}

#[test]
fn explicit_shortcuts_still_reach_the_app_while_the_ime_owns_text_input() {
    let mut keyboard = Keyboard::default();
    let mut save = BrowserKey {
        composing: true,
        ..key(
            "s",
            "KeyS",
            HeldModifiers {
                control: true,
                ..HeldModifiers::default()
            },
        )
    };
    assert_eq!(
        down(&mut keyboard, &save, KeyboardPlatform::Other),
        KeyDelivery::Down {
            event: KeyEvent {
                key: Key::Char('s'),
                modifiers: Modifiers::CONTROL,
                repeat: false
            },
            text: None
        }
    );
    save.key_code = 229;
    assert_eq!(
        down(&mut keyboard, &save, KeyboardPlatform::Other),
        KeyDelivery::Composing
    );
}

#[test]
fn native_fields_deliver_altgr_even_when_control_blocks_the_browser_text_event() {
    let mut keyboard = Keyboard::default();
    let mut routed = |browser: BrowserKey<'_>, native| {
        let KeyDelivery::Down { text, .. } = down(&mut keyboard, &browser, KeyboardPlatform::Other)
        else {
            panic!("the key should reach the application");
        };
        browser.held.text_delivery(text, native)
    };
    let altgr = HeldModifiers {
        control: true,
        alt: true,
        alt_graph: true,
        ..HeldModifiers::default()
    };
    assert_eq!(
        routed(key("@", "KeyQ", altgr), true),
        TextDelivery::Insert("@".to_owned())
    );
    assert_eq!(
        routed(key("q", "KeyQ", HeldModifiers::default()), true),
        TextDelivery::NativeField
    );
    assert_eq!(
        routed(key("q", "KeyQ", HeldModifiers::default()), false),
        TextDelivery::Insert("q".to_owned())
    );
    assert_eq!(
        routed(
            key(
                "q",
                "KeyQ",
                HeldModifiers {
                    alt_graph: false,
                    ..altgr
                }
            ),
            true
        ),
        TextDelivery::KeyOnly
    );
}

#[test]
fn only_the_browsers_own_paste_chord_is_left_to_the_browser() {
    let held = |control, meta, shift| HeldModifiers {
        control,
        meta,
        shift,
        ..HeldModifiers::default()
    };
    let chord = |code, held| BrowserKey {
        key: "v",
        code,
        held,
        repeat: false,
        composing: false,
        key_code: 0,
    };
    let windows = KeyboardPlatform::Other;
    let mac = KeyboardPlatform::Apple;
    assert!(chord("KeyV", held(true, false, false)).pastes(windows));
    assert!(!chord("KeyV", held(true, false, false)).pastes(mac));
    assert!(chord("KeyV", held(false, true, false)).pastes(mac));
    assert!(!chord("KeyV", held(true, false, true)).pastes(windows));
    assert!(!chord("KeyC", held(true, false, false)).pastes(windows));
}

#[test]
fn browser_scroll_physics_match_platform_expectations() {
    use aqua_ui::scroll_gesture::{Momentum, Overscroll, ScrollPhysics};

    assert_eq!(
        KeyboardPlatform::of("iPhone").scroll_physics(),
        ScrollPhysics {
            overscroll: Overscroll::Elastic,
            momentum: Momentum::System,
        }
    );
    assert_eq!(
        KeyboardPlatform::of("MacIntel").scroll_physics(),
        ScrollPhysics {
            overscroll: Overscroll::Elastic,
            momentum: Momentum::System,
        }
    );
    assert_eq!(
        KeyboardPlatform::of("Linux x86_64").scroll_physics(),
        ScrollPhysics {
            overscroll: Overscroll::Clamp,
            momentum: Momentum::Synthesized,
        }
    );
}
