use std::collections::HashMap;

use aqua_core::{InputEvent, Point, PointerEvent, Rect};
use aqua_protocol::{AquaWindowId, FrameReason};
use aqua_shell::{PopupPlacement, ShellError, ShellEvent};
use aqua_ui::overlay::{OverlayId, PopupSurface};

use super::looping::Host;
use super::platform::shell::Window;
use crate::runtime::Application;

pub(super) struct NativePopup {
    owner: AquaWindowId,
    overlay: OverlayId,
    window: Window,
    placement: PopupPlacement,
}

#[derive(Default)]
pub(super) struct NativePopups {
    open: HashMap<AquaWindowId, NativePopup>,
}

fn onto_owner(event: InputEvent, origin: Point) -> InputEvent {
    let moved = |point: Point| Point::new(point.x + origin.x, point.y + origin.y);
    let pointer = |pointer: PointerEvent| PointerEvent {
        position: moved(pointer.position),
        ..pointer
    };
    match event {
        InputEvent::PointerMove(at) => InputEvent::PointerMove(pointer(at)),
        InputEvent::PointerDown(at, button) => InputEvent::PointerDown(pointer(at), button),
        InputEvent::PointerUp(at, button) => InputEvent::PointerUp(pointer(at), button),
        InputEvent::Scroll { at, delta, phase } => InputEvent::Scroll {
            at: moved(at),
            delta,
            phase,
        },
        InputEvent::Gesture { at, phase, gesture } => InputEvent::Gesture {
            at: moved(at),
            phase,
            gesture,
        },
        InputEvent::PointerCancel { .. }
        | InputEvent::PointerLeft
        | InputEvent::KeyDown(_)
        | InputEvent::KeyUp(_)
        | InputEvent::ModifiersChanged(_)
        | InputEvent::TextInput { .. }
        | InputEvent::Ime(_)
        | InputEvent::ImeReplace { .. }
        | InputEvent::ImeSelect { .. }
        | InputEvent::Focused(_) => event,
    }
}

impl<A: Application + 'static> Host<A> {
    pub(super) fn offer_popup_surface(&mut self, id: AquaWindowId) {
        #[cfg(target_os = "linux")]
        let surface = PopupSurface::Compositor;
        #[cfg(any(windows, target_os = "macos"))]
        let surface = match self.shell.get(&id).copied() {
            None => return,
            Some(window) => match window.popup_screen() {
                Ok(screen) => PopupSurface::Native { screen },
                Err(error) => {
                    eprintln!("aqua: popups stay inside window {}: {error}", id.raw());
                    PopupSurface::Clamped
                }
            },
        };
        self.aqua.set_popup_surface(&mut self.app, id, surface);
    }

    pub(super) fn popup_event(&mut self, id: AquaWindowId, event: &ShellEvent) -> bool {
        let Some(popup) = self.popups.open.get(&id) else {
            return false;
        };
        let owner = popup.owner;
        let origin = popup.placement.frame.origin();
        match event {
            ShellEvent::Input(input) => {
                let input = onto_owner(input.clone(), origin);
                aqua_shell::Handler::window_event(self, owner, ShellEvent::Input(input));
            }
            ShellEvent::PointerLeft => {
                aqua_shell::Handler::window_event(self, owner, ShellEvent::PointerLeft);
            }
            ShellEvent::CloseRequested => self.dismiss_popups(owner),
            ShellEvent::Destroyed => {
                self.popups.open.remove(&id);
                self.aqua.detach_popup(&mut self.app, id);
                self.dismiss_popups(owner);
            }
            ShellEvent::Redraw => self
                .aqua
                .scheduler
                .request_frame(owner, FrameReason::EXPLICIT),
            ShellEvent::Resized { .. }
            | ShellEvent::Moved { .. }
            | ShellEvent::ScaleChanged { .. }
            | ShellEvent::DisplayChanged
            | ShellEvent::InsetsChanged(_)
            | ShellEvent::PostureChanged(_)
            | ShellEvent::OpenUrl(_)
            | ShellEvent::TextDismissed
            | ShellEvent::Focused(_)
            | ShellEvent::Minimized(_)
            | ShellEvent::Covered(_)
            | ShellEvent::Maximized(_)
            | ShellEvent::Fullscreen(_)
            | ShellEvent::FileDrag(_)
            | ShellEvent::PointerEntered
            | ShellEvent::CaptionHover(_)
            | ShellEvent::RawMouse { .. }
            | ShellEvent::PreferencesChanged => {}
        }
        true
    }

    pub(super) fn dismiss_popups(&mut self, owner: AquaWindowId) {
        if self.app.dismiss_detached_popups(owner) {
            self.aqua.scheduler.request_frame(owner, FrameReason::INPUT);
        }
    }

    pub(super) fn sync_popups(&mut self) {
        let mut wanted = Vec::new();
        for (&owner, &window) in &self.shell {
            let zoom = self.aqua.zoom_of(owner);
            wanted.extend(self.aqua.popup_frames(owner).iter().map(|popup| {
                let frame = popup.frame;
                let start = zoom.outward_point(frame.origin());
                let end = zoom.outward_point(Point::new(frame.right(), frame.bottom()));
                let placement = PopupPlacement {
                    frame: Rect::from_edges(start.x, start.y, end.x, end.y),
                };
                (owner, window, popup.overlay, placement)
            }));
        }
        let stale: Vec<AquaWindowId> = self
            .popups
            .open
            .iter()
            .filter(|(_, open)| {
                !wanted
                    .iter()
                    .any(|(owner, _, overlay, _)| (*owner, *overlay) == (open.owner, open.overlay))
            })
            .map(|(id, _)| *id)
            .collect();
        for id in stale {
            self.close_popup(id);
        }
        for (owner, window, overlay, placement) in wanted {
            if self.aqua.popup_frames(owner).is_empty() {
                continue;
            }
            let open = self
                .popups
                .open
                .values_mut()
                .find(|open| (open.owner, open.overlay) == (owner, overlay));
            let result = match open {
                Some(open) if open.placement == placement => Ok(()),
                Some(open) => open.window.place_popup(window, &placement).map(|()| {
                    open.placement = placement;
                }),
                None => self.open_popup(owner, window, overlay, placement),
            };
            if let Err(error) = result {
                self.fallback(owner, &error);
            }
        }
    }

    fn fallback(&mut self, owner: AquaWindowId, error: &ShellError) {
        eprintln!("aqua: popups stay inside window {}: {error}", owner.raw());
        self.aqua.clamp_popups(&mut self.app, owner);
        let stale: Vec<_> = self
            .popups
            .open
            .iter()
            .filter(|(_, popup)| popup.owner == owner)
            .map(|(id, _)| *id)
            .collect();
        for id in stale {
            self.close_popup(id);
        }
    }

    pub(super) fn follow_owner(&mut self, owner: AquaWindowId) {
        let Some(window) = self.shell.get(&owner).copied() else {
            return;
        };
        let result = self
            .popups
            .open
            .values()
            .filter(|popup| popup.owner == owner)
            .try_for_each(|popup| popup.window.place_popup(window, &popup.placement));
        if let Err(error) = result {
            self.fallback(owner, &error);
        }
    }

    fn open_popup(
        &mut self,
        owner: AquaWindowId,
        window: Window,
        overlay: OverlayId,
        placement: PopupPlacement,
    ) -> Result<(), ShellError> {
        let popup = window.open_popup(&placement)?;
        let id = popup.id();
        let render = self.popup_render(popup).inspect_err(|_| popup.destroy())?;
        let native = self.native_window(popup);
        self.popups.open.insert(
            id,
            NativePopup {
                owner,
                overlay,
                window: popup,
                placement,
            },
        );
        if !self
            .aqua
            .attach_popup(&mut self.app, owner, overlay, (id, native), render)
        {
            self.close_popup(id);
            self.aqua.clamp_popups(&mut self.app, owner);
        }
        Ok(())
    }

    fn close_popup(&mut self, id: AquaWindowId) {
        self.aqua.detach_popup(&mut self.app, id);
        if let Some(popup) = self.popups.open.remove(&id) {
            popup.window.destroy();
        }
    }
}
