use windows::Win32::Foundation::HWND;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, FlashWindowEx, GetForegroundWindow, GetWindowThreadProcessId,
    SetForegroundWindow, FLASHWINFO, FLASHW_TIMERNOFG, FLASHW_TRAY,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activation {
    Foreground,
    Refused,
}

fn holds_foreground(hwnd: HWND) -> bool {
    unsafe { GetForegroundWindow() == hwnd }
}

fn claim(hwnd: HWND) -> bool {
    unsafe { SetForegroundWindow(hwnd) }.as_bool() && holds_foreground(hwnd)
}

fn claim_through_foreground_thread(hwnd: HWND) -> bool {
    let ours = unsafe { GetCurrentThreadId() };
    let theirs = unsafe { GetWindowThreadProcessId(GetForegroundWindow(), None) };
    let attached =
        theirs != 0 && theirs != ours && unsafe { AttachThreadInput(ours, theirs, true) }.as_bool();
    let _ = unsafe { BringWindowToTop(hwnd) };
    let claimed = claim(hwnd);
    if attached {
        let _ = unsafe { AttachThreadInput(ours, theirs, false) };
    }
    claimed
}

fn flash(hwnd: HWND) {
    let info = FLASHWINFO {
        cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
        hwnd,
        dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
        uCount: 0,
        dwTimeout: 0,
    };
    let _ = unsafe { FlashWindowEx(&info) };
}

pub(crate) fn bring_forward(hwnd: HWND) -> Activation {
    match holds_foreground(hwnd) || claim(hwnd) || claim_through_foreground_thread(hwnd) {
        true => Activation::Foreground,
        false => {
            flash(hwnd);
            Activation::Refused
        }
    }
}
