use aqua_core::HidUsage;

struct Row {
    usage: u16,
    code: &'static str,
    evdev: u16,
    scan_code: u16,
    mac: Option<u16>,
}

const fn row(usage: u16, code: &'static str, evdev: u16, scan_code: u16, mac: Option<u16>) -> Row {
    Row {
        usage,
        code,
        evdev,
        scan_code,
        mac,
    }
}

const KEYS: &[Row] = &[
    row(0x04, "KeyA", 30, 0x1e, Some(0)),
    row(0x05, "KeyB", 48, 0x30, Some(11)),
    row(0x06, "KeyC", 46, 0x2e, Some(8)),
    row(0x07, "KeyD", 32, 0x20, Some(2)),
    row(0x08, "KeyE", 18, 0x12, Some(14)),
    row(0x09, "KeyF", 33, 0x21, Some(3)),
    row(0x0a, "KeyG", 34, 0x22, Some(5)),
    row(0x0b, "KeyH", 35, 0x23, Some(4)),
    row(0x0c, "KeyI", 23, 0x17, Some(34)),
    row(0x0d, "KeyJ", 36, 0x24, Some(38)),
    row(0x0e, "KeyK", 37, 0x25, Some(40)),
    row(0x0f, "KeyL", 38, 0x26, Some(37)),
    row(0x10, "KeyM", 50, 0x32, Some(46)),
    row(0x11, "KeyN", 49, 0x31, Some(45)),
    row(0x12, "KeyO", 24, 0x18, Some(31)),
    row(0x13, "KeyP", 25, 0x19, Some(35)),
    row(0x14, "KeyQ", 16, 0x10, Some(12)),
    row(0x15, "KeyR", 19, 0x13, Some(15)),
    row(0x16, "KeyS", 31, 0x1f, Some(1)),
    row(0x17, "KeyT", 20, 0x14, Some(17)),
    row(0x18, "KeyU", 22, 0x16, Some(32)),
    row(0x19, "KeyV", 47, 0x2f, Some(9)),
    row(0x1a, "KeyW", 17, 0x11, Some(13)),
    row(0x1b, "KeyX", 45, 0x2d, Some(7)),
    row(0x1c, "KeyY", 21, 0x15, Some(16)),
    row(0x1d, "KeyZ", 44, 0x2c, Some(6)),
    row(0x1e, "Digit1", 2, 0x02, Some(18)),
    row(0x1f, "Digit2", 3, 0x03, Some(19)),
    row(0x20, "Digit3", 4, 0x04, Some(20)),
    row(0x21, "Digit4", 5, 0x05, Some(21)),
    row(0x22, "Digit5", 6, 0x06, Some(23)),
    row(0x23, "Digit6", 7, 0x07, Some(22)),
    row(0x24, "Digit7", 8, 0x08, Some(26)),
    row(0x25, "Digit8", 9, 0x09, Some(28)),
    row(0x26, "Digit9", 10, 0x0a, Some(25)),
    row(0x27, "Digit0", 11, 0x0b, Some(29)),
    row(0x28, "Enter", 28, 0x1c, Some(36)),
    row(0x29, "Escape", 1, 0x01, Some(53)),
    row(0x2a, "Backspace", 14, 0x0e, Some(51)),
    row(0x2b, "Tab", 15, 0x0f, Some(48)),
    row(0x2c, "Space", 57, 0x39, Some(49)),
    row(0x2d, "Minus", 12, 0x0c, Some(27)),
    row(0x2e, "Equal", 13, 0x0d, Some(24)),
    row(0x2f, "BracketLeft", 26, 0x1a, Some(33)),
    row(0x30, "BracketRight", 27, 0x1b, Some(30)),
    row(0x31, "Backslash", 43, 0x2b, Some(42)),
    row(0x33, "Semicolon", 39, 0x27, Some(41)),
    row(0x34, "Quote", 40, 0x28, Some(39)),
    row(0x35, "Backquote", 41, 0x29, Some(50)),
    row(0x36, "Comma", 51, 0x33, Some(43)),
    row(0x37, "Period", 52, 0x34, Some(47)),
    row(0x38, "Slash", 53, 0x35, Some(44)),
    row(0x39, "CapsLock", 58, 0x3a, Some(57)),
    row(0x3a, "F1", 59, 0x3b, Some(122)),
    row(0x3b, "F2", 60, 0x3c, Some(120)),
    row(0x3c, "F3", 61, 0x3d, Some(99)),
    row(0x3d, "F4", 62, 0x3e, Some(118)),
    row(0x3e, "F5", 63, 0x3f, Some(96)),
    row(0x3f, "F6", 64, 0x40, Some(97)),
    row(0x40, "F7", 65, 0x41, Some(98)),
    row(0x41, "F8", 66, 0x42, Some(100)),
    row(0x42, "F9", 67, 0x43, Some(101)),
    row(0x43, "F10", 68, 0x44, Some(109)),
    row(0x44, "F11", 87, 0x57, Some(103)),
    row(0x45, "F12", 88, 0x58, Some(111)),
    row(0x46, "PrintScreen", 99, 0xe037, None),
    row(0x47, "ScrollLock", 70, 0x46, None),
    row(0x48, "Pause", 119, 0xe11d, None),
    row(0x49, "Insert", 110, 0xe052, Some(114)),
    row(0x4a, "Home", 102, 0xe047, Some(115)),
    row(0x4b, "PageUp", 104, 0xe049, Some(116)),
    row(0x4c, "Delete", 111, 0xe053, Some(117)),
    row(0x4d, "End", 107, 0xe04f, Some(119)),
    row(0x4e, "PageDown", 109, 0xe051, Some(121)),
    row(0x4f, "ArrowRight", 106, 0xe04d, Some(124)),
    row(0x50, "ArrowLeft", 105, 0xe04b, Some(123)),
    row(0x51, "ArrowDown", 108, 0xe050, Some(125)),
    row(0x52, "ArrowUp", 103, 0xe048, Some(126)),
    row(0x53, "NumLock", 69, 0xe045, Some(71)),
    row(0x54, "NumpadDivide", 98, 0xe035, Some(75)),
    row(0x55, "NumpadMultiply", 55, 0x37, Some(67)),
    row(0x56, "NumpadSubtract", 74, 0x4a, Some(78)),
    row(0x57, "NumpadAdd", 78, 0x4e, Some(69)),
    row(0x58, "NumpadEnter", 96, 0xe01c, Some(76)),
    row(0x59, "Numpad1", 79, 0x4f, Some(83)),
    row(0x5a, "Numpad2", 80, 0x50, Some(84)),
    row(0x5b, "Numpad3", 81, 0x51, Some(85)),
    row(0x5c, "Numpad4", 75, 0x4b, Some(86)),
    row(0x5d, "Numpad5", 76, 0x4c, Some(87)),
    row(0x5e, "Numpad6", 77, 0x4d, Some(88)),
    row(0x5f, "Numpad7", 71, 0x47, Some(89)),
    row(0x60, "Numpad8", 72, 0x48, Some(91)),
    row(0x61, "Numpad9", 73, 0x49, Some(92)),
    row(0x62, "Numpad0", 82, 0x52, Some(82)),
    row(0x63, "NumpadDecimal", 83, 0x53, Some(65)),
    row(0x64, "IntlBackslash", 86, 0x56, Some(10)),
    row(0x65, "ContextMenu", 127, 0xe05d, Some(110)),
    row(0x67, "NumpadEqual", 117, 0x59, Some(81)),
    row(0x68, "F13", 183, 0x64, Some(105)),
    row(0x69, "F14", 184, 0x65, Some(107)),
    row(0x6a, "F15", 185, 0x66, Some(113)),
    row(0x6b, "F16", 186, 0x67, Some(106)),
    row(0x6c, "F17", 187, 0x68, Some(64)),
    row(0x6d, "F18", 188, 0x69, Some(79)),
    row(0x6e, "F19", 189, 0x6a, Some(80)),
    row(0x6f, "F20", 190, 0x6b, Some(90)),
    row(0x70, "F21", 191, 0x6c, None),
    row(0x71, "F22", 192, 0x6d, None),
    row(0x72, "F23", 193, 0x6e, None),
    row(0x73, "F24", 194, 0x76, None),
    row(0x7f, "AudioVolumeMute", 113, 0xe020, Some(74)),
    row(0x80, "AudioVolumeUp", 115, 0xe030, Some(72)),
    row(0x81, "AudioVolumeDown", 114, 0xe02e, Some(73)),
    row(0x85, "NumpadComma", 121, 0x7e, Some(95)),
    row(0x87, "IntlRo", 89, 0x73, Some(94)),
    row(0x88, "KanaMode", 93, 0x70, None),
    row(0x89, "IntlYen", 124, 0x7d, Some(93)),
    row(0x8a, "Convert", 92, 0x79, None),
    row(0x8b, "NonConvert", 94, 0x7b, None),
    row(0x90, "Lang1", 122, 0x72, Some(104)),
    row(0x91, "Lang2", 123, 0x71, Some(102)),
    row(0xe0, "ControlLeft", 29, 0x1d, Some(59)),
    row(0xe1, "ShiftLeft", 42, 0x2a, Some(56)),
    row(0xe2, "AltLeft", 56, 0x38, Some(58)),
    row(0xe3, "MetaLeft", 125, 0xe05b, Some(55)),
    row(0xe4, "ControlRight", 97, 0xe01d, Some(62)),
    row(0xe5, "ShiftRight", 54, 0x36, Some(60)),
    row(0xe6, "AltRight", 100, 0xe038, Some(61)),
    row(0xe7, "MetaRight", 126, 0xe05c, Some(54)),
];

fn find(matches: impl Fn(&Row) -> bool) -> Option<HidUsage> {
    KEYS.iter()
        .find(|row| matches(row))
        .map(|row| HidUsage::new(row.usage))
}

pub fn from_browser_code(code: &str) -> Option<HidUsage> {
    find(|row| row.code == code)
}

pub fn from_evdev(key: u32) -> Option<HidUsage> {
    find(|row| u32::from(row.evdev) == key)
}

pub fn from_mac_key_code(key: u16) -> Option<HidUsage> {
    find(|row| row.mac == Some(key))
}

pub fn from_scan_code(scan_code: u8, extended: bool) -> Option<HidUsage> {
    let full = match (scan_code, extended) {
        (0x45, true) => 0xE045,
        (0x45, false) => 0xE11D,
        (0x54, false) => 0xE037,
        (0x46, true) => 0xE11D,
        (code, true) => 0xE000 | u16::from(code),
        (code, false) => u16::from(code),
    };
    find(|row| row.scan_code == full)
}
