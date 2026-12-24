use crate::state;
use aqua_core::{HardwareKey, HidUsage, KeyChange, KeyboardCapture};
use aqua_shell::{hardware_keys, ShellEvent};
use std::cell::{Cell, RefCell};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT,
    LLKHF_ALTDOWN, LLKHF_EXTENDED, LLKHF_UP, WH_KEYBOARD_LL,
};

struct SystemKeys(HHOOK);

impl Drop for SystemKeys {
    fn drop(&mut self) {
        if let Err(error) = unsafe { UnhookWindowsHookEx(self.0) } {
            eprintln!("aqua: UnhookWindowsHookEx: {error}");
        }
    }
}

thread_local! {
    static CAPTURED: Cell<Option<isize>> = const { Cell::new(None) };
    static SYSTEM_KEYS: RefCell<Option<SystemKeys>> = const { RefCell::new(None) };
    static TAKEN: RefCell<Vec<HidUsage>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn captured(hwnd: isize) -> bool {
    CAPTURED.get() == Some(hwnd)
}

pub(crate) fn set(hwnd: isize, capture: KeyboardCapture, focused: bool) {
    match capture {
        KeyboardCapture::Held if !captured(hwnd) => {
            CAPTURED.set(Some(hwnd));
            if focused {
                focus_changed(hwnd, true);
            }
        }
        KeyboardCapture::Released if captured(hwnd) => {
            CAPTURED.set(None);
            release();
        }
        KeyboardCapture::Held | KeyboardCapture::Released => {}
    }
}

pub(crate) fn focus_changed(hwnd: isize, focused: bool) {
    if !captured(hwnd) {
        return;
    }
    release();
    if focused {
        match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(system_key), None, 0) } {
            Ok(hook) => {
                SYSTEM_KEYS.set(Some(SystemKeys(hook)));
            }
            Err(error) => eprintln!("aqua: SetWindowsHookExW(WH_KEYBOARD_LL): {error}"),
        }
    }
}

fn release() {
    SYSTEM_KEYS.set(None);
    TAKEN.with_borrow_mut(Vec::clear);
}

pub(crate) fn key(hwnd: isize, lparam: isize, pressed: bool) {
    if !captured(hwnd) {
        return;
    }
    let bits = lparam as usize;
    let Some(usage) = hardware_keys::from_scan_code((bits >> 16 & 0xFF) as u8, bits >> 24 & 1 == 1)
    else {
        return;
    };
    let change = match (pressed, crate::input::is_repeat(lparam)) {
        (true, true) => KeyChange::Repeat,
        (true, false) => KeyChange::Down,
        (false, _) => KeyChange::Up,
    };
    state::emit(hwnd, ShellEvent::HardwareKey(HardwareKey { usage, change }));
}

fn take(event: &KBDLLHOOKSTRUCT) -> Option<HardwareKey> {
    let extended = event.flags.contains(LLKHF_EXTENDED);
    let usage = hardware_keys::from_scan_code(event.scanCode as u8, extended)?;
    let released = event.flags.contains(LLKHF_UP);
    TAKEN.with_borrow_mut(|taken| {
        let held = taken.contains(&usage);
        let change = match (released, held) {
            (true, true) => {
                taken.retain(|key| *key != usage);
                KeyChange::Up
            }
            (true, false) => return None,
            (false, true) => KeyChange::Repeat,
            (false, false) => {
                let control = unsafe { GetAsyncKeyState(i32::from(VK_CONTROL.0)) } < 0;
                let alt = event.flags.contains(LLKHF_ALTDOWN);
                if !crate::input::belongs_to_the_system(event.vkCode, alt, control) {
                    return None;
                }
                taken.push(usage);
                KeyChange::Down
            }
        };
        Some(HardwareKey { usage, change })
    })
}

unsafe extern "system" fn system_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && let Some(hwnd) = CAPTURED.get()
        && let Some(key) = take(unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) })
    {
        state::emit(hwnd, ShellEvent::HardwareKey(key));
        return LRESULT(1);
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
