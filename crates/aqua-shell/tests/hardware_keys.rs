use aqua_shell::hardware_keys::{from_browser_code, from_evdev, from_mac_key_code, from_scan_code};

#[test]
fn every_platform_names_the_same_key() {
    for (code, evdev, scan, mac) in [
        ("KeyQ", 16, (0x10, false), 12),
        ("Slash", 53, (0x35, false), 44),
        ("NumpadDivide", 98, (0x35, true), 75),
        ("Enter", 28, (0x1C, false), 36),
        ("NumpadEnter", 96, (0x1C, true), 76),
        ("ControlLeft", 29, (0x1D, false), 59),
        ("ControlRight", 97, (0x1D, true), 62),
        ("ShiftRight", 54, (0x36, false), 60),
        ("MetaLeft", 125, (0x5B, true), 55),
        ("ArrowUp", 103, (0x48, true), 126),
        ("Numpad8", 72, (0x48, false), 91),
        ("NumLock", 69, (0x45, true), 71),
    ] {
        let usage = from_browser_code(code);
        assert!(usage.is_some(), "{code}");
        assert_eq!(from_evdev(evdev), usage, "{code}");
        assert_eq!(from_scan_code(scan.0, scan.1), usage, "{code}");
        assert_eq!(from_mac_key_code(mac), usage, "{code}");
    }
}

#[test]
fn pause_and_num_lock_share_a_scan_code_but_stay_apart() {
    assert_eq!(from_scan_code(0x45, false), from_browser_code("Pause"));
    assert_eq!(from_scan_code(0x45, true), from_browser_code("NumLock"));
    assert_eq!(
        from_scan_code(0x54, false),
        from_browser_code("PrintScreen")
    );
}
