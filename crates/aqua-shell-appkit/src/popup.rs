use crate::{state, AccessHooks, ScreenRect, ShellError, Window, WindowOptions};
use aqua_core::Rect;
use aqua_shell::PopupPlacement;
use objc2_foundation::{NSPoint, NSRect, NSSize};
use std::ffi::c_void;
use std::ptr::null_mut;

struct PopupAccess(Window);

unsafe impl AccessHooks for PopupAccess {
    fn children(&mut self) -> *mut c_void {
        null_mut()
    }

    fn focused(&mut self) -> *mut c_void {
        null_mut()
    }

    fn hit_test(&mut self, screen_point: (f64, f64)) -> *mut c_void {
        state::window(self.0.id(), |owner| owner.access.clone())
            .flatten()
            .map_or_else(null_mut, |access| {
                access.borrow_mut().hit_test(screen_point)
            })
    }
}

impl Window {
    fn popup_anchor(self) -> Result<ScreenRect, ShellError> {
        self.view_on_screen().ok_or_else(|| {
            ShellError::AppKit(
                "convertRectToScreen",
                format!("owner {} was destroyed", self.id().raw()),
            )
        })
    }

    pub fn popup_screen(self) -> Result<Rect, ShellError> {
        let anchor = self.popup_anchor()?;
        let screen = state::native(self.id())
            .and_then(|window| window.screen())
            .ok_or_else(|| {
                ShellError::AppKit(
                    "NSScreen.visibleFrame",
                    format!("owner {} has no screen", self.id().raw()),
                )
            })?;
        let work = screen.visibleFrame();
        let left = work.origin.x - anchor.x;
        let bottom = anchor.y + anchor.height - work.origin.y;
        Ok(Rect::from_edges(
            left as f32,
            (bottom - work.size.height) as f32,
            (left + work.size.width) as f32,
            bottom as f32,
        ))
    }

    pub fn open_popup(self, placement: &PopupPlacement) -> Result<Window, ShellError> {
        let anchor = self.popup_anchor()?;
        let popup = Window::create(&WindowOptions {
            owner: Some(self.id()),
            ..WindowOptions::popup(placement)
        })?;
        popup.set_access_hooks(Some(Box::new(PopupAccess(self))));
        popup.position_popup(anchor, placement);
        Ok(popup)
    }

    pub fn place_popup(self, owner: Window, placement: &PopupPlacement) -> Result<(), ShellError> {
        self.position_popup(owner.popup_anchor()?, placement);
        Ok(())
    }

    fn position_popup(self, anchor: ScreenRect, placement: &PopupPlacement) {
        let frame = placement.frame;
        let origin = NSPoint::new(
            anchor.x + f64::from(frame.x),
            anchor.y + anchor.height - f64::from(frame.bottom()),
        );
        let size = NSSize::new(f64::from(frame.w), f64::from(frame.h));
        let native = state::native(self.id()).expect("invariant: the host owns the open popup");
        native.setFrame_display(NSRect::new(origin, size), true);
    }
}
