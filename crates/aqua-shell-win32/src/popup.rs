use crate::event::{win32, ShellError, WindowKind, WindowOptions};
use crate::state;
use crate::window::Window;
use crate::wndproc::hwnd_from;
use aqua_core::Rect;
use aqua_shell::PopupPlacement;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindow, SetWindowPos, GW_OWNER, SWP_NOACTIVATE, SWP_NOZORDER,
};

pub(crate) fn accessibility_provider(hwnd: isize) -> isize {
    if state::window(hwnd, |window| window.kind) != Some(WindowKind::Popup) {
        return hwnd;
    }
    match unsafe { GetWindow(hwnd_from(hwnd), GW_OWNER) } {
        Ok(owner) => owner.0 as isize,
        Err(error) => {
            eprintln!("aqua: popup {hwnd} lost its accessibility owner: {error}");
            hwnd
        }
    }
}

impl Window {
    pub fn open_popup(self, placement: &PopupPlacement) -> Result<Window, ShellError> {
        let (x, y, _, _) = placement.physical(self.client_origin()?, self.scale());
        let popup = Window::create(&WindowOptions {
            position: Some((x, y)),
            owner: Some(self.id()),
            ..WindowOptions::popup(placement)
        })?;
        match popup.place_popup(self, placement) {
            Ok(()) => Ok(popup),
            Err(error) => {
                popup.destroy();
                Err(error)
            }
        }
    }

    pub fn place_popup(self, owner: Window, placement: &PopupPlacement) -> Result<(), ShellError> {
        let scale = owner.scale();
        state::window(self.hwnd, |window| window.scale = scale);
        let (x, y, width, height) = placement.physical(owner.client_origin()?, scale);
        unsafe {
            SetWindowPos(
                hwnd_from(self.hwnd),
                None,
                x,
                y,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        }
        .map_err(|error| win32("SetWindowPos", error))
    }

    pub fn popup_screen(self) -> Result<Rect, ShellError> {
        let monitor = self
            .monitor()
            .ok_or(ShellError::Win32("GetMonitorInfoW", 0))?;
        let (x, y) = self.client_origin()?;
        let scale = self.scale();
        let logical = |value: i32| (f64::from(value) / scale) as f32;
        let (left, top, right, bottom) = monitor.work_area;
        Ok(Rect::from_edges(
            logical(left - x),
            logical(top - y),
            logical(right - x),
            logical(bottom - y),
        ))
    }

    fn client_origin(self) -> Result<(i32, i32), ShellError> {
        let mut origin = POINT::default();
        match unsafe { ClientToScreen(hwnd_from(self.hwnd), &mut origin) }.as_bool() {
            true => Ok((origin.x, origin.y)),
            false => Err(ShellError::Win32("ClientToScreen", 0)),
        }
    }
}
