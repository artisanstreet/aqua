use crate::event::{win32, ShellError, ShellEvent};
use crate::state;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromRect, MonitorFromWindow, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongW, GetWindowPlacement, IsIconic, IsWindowVisible, IsZoomed, SetWindowLongW,
    SetWindowPlacement, SetWindowPos, ShowWindow, GWL_STYLE, SET_WINDOW_POS_FLAGS,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SW_HIDE, SW_RESTORE, WINDOWPLACEMENT, WINDOW_STYLE, WS_CAPTION, WS_MAXIMIZE, WS_MINIMIZE,
    WS_THICKFRAME,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Presentation {
    Windowed,
    Fullscreen(Windowed),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Windowed {
    placement: WINDOWPLACEMENT,
    style: WINDOW_STYLE,
}

impl Presentation {
    pub(crate) fn is_fullscreen(self) -> bool {
        matches!(self, Presentation::Fullscreen(_))
    }
}

pub(crate) fn fullscreen_style(windowed: WINDOW_STYLE) -> WINDOW_STYLE {
    windowed & !(WS_CAPTION | WS_THICKFRAME | WS_MAXIMIZE | WS_MINIMIZE)
}

fn monitor_bounds(monitor: HMONITOR) -> Result<RECT, ShellError> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    match unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        true => Ok(info.rcMonitor),
        false => Err(ShellError::Win32("GetMonitorInfoW", 0)),
    }
}

fn cover(hwnd: HWND, bounds: RECT, flags: SET_WINDOW_POS_FLAGS) -> Result<(), ShellError> {
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            bounds.left,
            bounds.top,
            bounds.right - bounds.left,
            bounds.bottom - bounds.top,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | flags,
        )
    }
    .map_err(|e| win32("SetWindowPos", e))
}

fn presentation(hwnd: HWND) -> Presentation {
    state::window(hwnd.0 as isize, |w| w.presentation).unwrap_or_else(|| {
        unreachable!(
            "invariant: fullscreen changes only reach live shell windows, {hwnd:?} is gone"
        )
    })
}

pub(crate) fn enter(hwnd: HWND) -> Result<(), ShellError> {
    match presentation(hwnd) {
        Presentation::Fullscreen(_) => Ok(()),
        Presentation::Windowed => {
            if unsafe { IsIconic(hwnd) }.as_bool() {
                let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
            }
            let mut placement = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            unsafe { GetWindowPlacement(hwnd, &mut placement) }
                .map_err(|e| win32("GetWindowPlacement", e))?;
            if unsafe { IsZoomed(hwnd) }.as_bool() {
                let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
            }
            let style = WINDOW_STYLE(unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32);
            let bounds =
                monitor_bounds(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })?;
            state::window(hwnd.0 as isize, |w| {
                w.presentation = Presentation::Fullscreen(Windowed { placement, style })
            });
            unsafe { SetWindowLongW(hwnd, GWL_STYLE, fullscreen_style(style).0 as i32) };
            cover(hwnd, bounds, SWP_FRAMECHANGED)?;
            state::emit(hwnd.0 as isize, ShellEvent::Fullscreen(true));
            Ok(())
        }
    }
}

pub(crate) fn leave(hwnd: HWND) -> Result<(), ShellError> {
    match presentation(hwnd) {
        Presentation::Windowed => Ok(()),
        Presentation::Fullscreen(windowed) => {
            state::window(hwnd.0 as isize, |w| w.presentation = Presentation::Windowed);
            let mut placement = windowed.placement;
            if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                placement.showCmd = SW_HIDE.0 as u32;
            }
            unsafe { SetWindowLongW(hwnd, GWL_STYLE, windowed.style.0 as i32) };
            unsafe { SetWindowPlacement(hwnd, &placement) }
                .map_err(|e| win32("SetWindowPlacement", e))?;
            unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                )
            }
            .map_err(|e| win32("SetWindowPos", e))?;
            state::emit(hwnd.0 as isize, ShellEvent::Fullscreen(false));
            Ok(())
        }
    }
}

pub(crate) fn refit(hwnd: HWND) -> Result<(), ShellError> {
    match presentation(hwnd) {
        Presentation::Windowed => Ok(()),
        Presentation::Fullscreen(_) => cover(
            hwnd,
            monitor_bounds(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })?,
            Default::default(),
        ),
    }
}

pub(crate) fn refit_to(hwnd: HWND, suggested: &RECT) -> Result<(), ShellError> {
    cover(
        hwnd,
        monitor_bounds(unsafe { MonitorFromRect(suggested, MONITOR_DEFAULTTONEAREST) })?,
        Default::default(),
    )
}
