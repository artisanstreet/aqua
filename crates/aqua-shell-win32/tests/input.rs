use aqua_core::{ImeEvent, InputEvent, Key, Modifiers, NamedKey, PointerButton, ScrollDelta};
use aqua_protocol::ImeCommand;
use aqua_shell_win32::input::*;

fn turned(axis: WheelAxis, device: WheelDevice, raw_delta: i16, setting: u32) -> ScrollDelta {
    wheel_scroll(&WheelMessage {
        axis,
        device,
        raw_delta,
        step: WheelStep::from_setting(setting),
        page: 600.0,
    })
}

#[test]
fn a_wheel_notch_scrolls_in_proportion_to_the_lines_the_user_chose() {
    use WheelAxis::{Horizontal, Vertical};
    use WheelDevice::Wheel;
    assert_eq!(
        turned(Vertical, Wheel, 120, 3),
        ScrollDelta::Lines { x: 0.0, y: -1.0 }
    );
    assert_eq!(
        turned(Vertical, Wheel, -240, 6),
        ScrollDelta::Lines { x: 0.0, y: 4.0 }
    );
    assert_eq!(
        turned(Horizontal, Wheel, 120, 3),
        ScrollDelta::Lines { x: 1.0, y: 0.0 }
    );
    let one_line = turned(Vertical, Wheel, -120, 1).logical().y;
    assert!(
        (one_line - ScrollDelta::NOTCH_PIXELS / 3.0).abs() < 0.01,
        "{one_line}"
    );
    assert!(
        turned(Vertical, Wheel, 120, 0).is_zero(),
        "zero lines turns the wheel off"
    );
    assert_eq!(wheel_delta((0xFF88usize) << 16), -120);
}

#[test]
fn fine_grained_and_touchpad_turns_become_pixels_at_the_same_speed_as_a_notch() {
    use WheelAxis::Vertical;
    let sum = |device, raw: i16, count: usize| -> f32 {
        (0..count)
            .map(|_| match turned(Vertical, device, raw, 3) {
                ScrollDelta::Pixels { y, .. } => y,
                ScrollDelta::Lines { .. } => f32::NAN,
            })
            .sum()
    };
    assert!((sum(WheelDevice::Wheel, -15, 8) - ScrollDelta::NOTCH_PIXELS).abs() < 0.01);
    assert!((sum(WheelDevice::Touchpad, -120, 2) - 2.0 * ScrollDelta::NOTCH_PIXELS).abs() < 0.01);
}

#[test]
fn a_page_scroll_setting_moves_one_page_per_notch_in_pixels() {
    assert_eq!(
        turned(
            WheelAxis::Vertical,
            WheelDevice::Wheel,
            -120,
            WHEEL_PAGESCROLL
        ),
        ScrollDelta::Pixels { x: 0.0, y: 600.0 }
    );
}

#[test]
fn lparam_points_are_signed_per_word() {
    assert_eq!(point_from_lparam(0x0010_0020), (0x20, 0x10));
    assert_eq!(
        point_from_lparam(((-5i16 as u16 as isize) << 16) | (-7i16 as u16 as isize)),
        (-7, -5)
    );
}

#[test]
fn named_keys_take_priority_over_characters() {
    assert_eq!(resolve_key(0x25, Some('%')), Key::Named(NamedKey::Left));
    assert_eq!(resolve_key(0x70, None), Key::Named(NamedKey::Function(1)));
    assert_eq!(resolve_key(0x87, None), Key::Named(NamedKey::Function(24)));
    assert_eq!(resolve_key(0x41, Some('a')), Key::Char('a'));
    assert_eq!(resolve_key(0x20, None), Key::Char(' '));
    assert_eq!(resolve_key(0xE7, None), Key::Named(NamedKey::Unidentified));
    assert_eq!(
        resolve_key(0x41, Some('\u{1}')),
        Key::Named(NamedKey::Unidentified)
    );
}

#[test]
fn modifier_chords_classify_as_shortcuts_except_altgr() {
    let ctrl = modifiers(false, true, false, false);
    assert!(is_shortcut(ctrl));
    assert!(!is_shortcut(modifiers(true, false, false, false)));
    assert!(!is_shortcut(modifiers(false, true, true, false)));
    assert!(is_shortcut(modifiers(false, false, false, true)));
    assert!(modifiers(true, true, true, true).contains(Modifiers::LOGO));
    assert_eq!(modifiers(false, false, false, false), Modifiers::NONE);
}

#[test]
fn extra_buttons_map_to_distinct_bits() {
    assert_eq!(
        button(PointerButtonSource::Left),
        (PointerButton::Primary, 1)
    );
    assert_eq!(
        button(PointerButtonSource::Right),
        (PointerButton::Secondary, 2)
    );
    assert_eq!(
        button(PointerButtonSource::Middle),
        (PointerButton::Middle, 4)
    );
    assert_eq!(
        button(PointerButtonSource::X(1)),
        (PointerButton::Extra(3), 8)
    );
    assert_eq!(
        button(PointerButtonSource::X(2)),
        (PointerButton::Extra(4), 16)
    );
}

#[test]
fn utf16_assembler_joins_surrogates_and_drops_controls() {
    let mut assembler = Utf16Assembler::default();
    assert_eq!(assembler.push(0xD83D), None);
    assert_eq!(assembler.push(0xDE00), Some("\u{1F600}".into()));
    assert_eq!(assembler.push(0x0008), None);
    assert_eq!(assembler.push(0x000D), None);
    assert_eq!(assembler.push(u16::from(b'x')), Some("x".into()));
    assert_eq!(assembler.push(0xDC00), None);
    assert_eq!(assembler.push(0xD83D), None);
    assert_eq!(assembler.push(u16::from(b'y')), Some("y".into()));
}

#[test]
fn modifier_keys_are_recognized_by_virtual_key() {
    assert!(is_modifier_key(0x10));
    assert!(is_modifier_key(0xA3));
    assert!(is_modifier_key(0x5B));
    assert!(!is_modifier_key(0x41));
}

#[test]
fn clipboard_window_messages_become_control_shortcuts() {
    let paste = clipboard_shortcut(WM_PASTE).expect("paste");
    assert_eq!(paste.key, Key::Char('v'));
    assert_eq!(paste.modifiers, Modifiers::CONTROL);
    assert_eq!(
        clipboard_shortcut(WM_COPY).expect("copy").key,
        Key::Char('c')
    );
    assert_eq!(clipboard_shortcut(WM_CUT).expect("cut").key, Key::Char('x'));
    assert_eq!(clipboard_shortcut(0x0100), None);
}

#[test]
fn only_a_bare_menu_key_is_ignored_so_alt_space_still_opens_the_system_menu() {
    const SC_KEYMENU: usize = 0xF100;
    const SC_MAXIMIZE: usize = 0xF030;
    assert!(is_bare_menu_key(SC_KEYMENU, 0));
    assert!(is_bare_menu_key(SC_KEYMENU | 0x2, 0));
    assert!(!is_bare_menu_key(SC_KEYMENU, ' ' as isize));
    assert!(!is_bare_menu_key(SC_MAXIMIZE, 0));
}

#[test]
fn a_dead_key_previews_the_accent_until_windows_produces_the_character() {
    let mut text = Utf16Assembler::default();
    assert_eq!(
        text.dead_key('´' as u16),
        vec![
            InputEvent::Ime(ImeEvent::Start),
            InputEvent::Ime(ImeEvent::Update {
                marked: "´".into(),
                cursor: Some((2, 2)),
                clauses: Vec::new(),
            }),
        ]
    );
    assert_eq!(
        text.character('é' as u16),
        Some(InputEvent::Ime(ImeEvent::Commit { text: "é".into() }))
    );
    assert_eq!(
        text.character('!' as u16),
        Some(InputEvent::TextInput { text: "!".into() })
    );
    assert!(!text.has_dead_key());
}

#[test]
fn an_uncombined_accent_and_the_following_character_are_inserted_once_each() {
    let mut text = Utf16Assembler::default();
    text.dead_key('^' as u16);
    assert_eq!(
        text.character('^' as u16),
        Some(InputEvent::Ime(ImeEvent::Commit { text: "^".into() }))
    );
    assert_eq!(text.character(0xD83D), None);
    assert_eq!(
        text.character(0xDE00),
        Some(InputEvent::TextInput {
            text: "😀".into()
        })
    );
}

#[test]
fn commit_cancel_and_focus_changes_end_a_dead_key_without_consuming_later_typing() {
    let mut text = Utf16Assembler::default();
    text.dead_key('^' as u16);
    assert_eq!(
        text.command(&ImeCommand::CommitComposition),
        KeyResponse::End(ImeEvent::Commit { text: "^".into() })
    );
    assert_eq!(
        text.command(&ImeCommand::CommitComposition),
        KeyResponse::Forward
    );
    text.dead_key('~' as u16);
    assert_eq!(
        text.command(&ImeCommand::CancelComposition),
        KeyResponse::End(ImeEvent::Cancel)
    );
    text.dead_key('`' as u16);
    assert_eq!(text.command(&ImeCommand::Disable), KeyResponse::Reset);
    assert_eq!(
        text.character('e' as u16),
        Some(InputEvent::TextInput { text: "e".into() })
    );
    text.dead_key('^' as u16);
    assert_eq!(text.character(0xD83D), None);
    assert_eq!(
        text.finish(EndKey::Commit),
        Some(ImeEvent::Commit { text: "^".into() })
    );
    assert_eq!(text.character(0xDE00), None);
}

#[test]
fn only_shortcuts_windows_would_act_on_are_taken_from_it() {
    const TAB: u32 = 0x09;
    const ESCAPE: u32 = 0x1B;
    const LEFT_WINDOWS: u32 = 0x5B;
    const LETTER_A: u32 = 0x41;
    assert!(belongs_to_the_system(LEFT_WINDOWS, false, false));
    assert!(belongs_to_the_system(TAB, true, false));
    assert!(!belongs_to_the_system(TAB, false, true));
    assert!(belongs_to_the_system(ESCAPE, false, true));
    assert!(!belongs_to_the_system(ESCAPE, false, false));
    assert!(!belongs_to_the_system(LETTER_A, true, true));
}
