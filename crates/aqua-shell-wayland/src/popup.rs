use crate::looping::emit;
use crate::state::{self, Shell, WindowState};
use crate::toplevel::{Handshake, Role};
use crate::unsupported::Unsupported;
use crate::window::Window;
use aqua_protocol::WindowId;
use aqua_shell::{PopupPlacement, ShellError, ShellEvent, WindowOptions};
use wayland_client::{delegate_noop, Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::xdg::shell::client::xdg_popup::{self, XdgPopup};
use wayland_protocols::xdg::shell::client::xdg_positioner::{
    Anchor, ConstraintAdjustment, Gravity, XdgPositioner,
};
use wayland_protocols::xdg::shell::client::xdg_surface::XdgSurface;
use wayland_protocols::xdg::shell::client::xdg_wm_base::XdgWmBase;

pub(crate) struct Popup {
    pub xdg_surface: XdgSurface,
    popup: XdgPopup,
    pub handshake: Handshake,
    size: Option<(i32, i32)>,
}

impl Drop for Popup {
    fn drop(&mut self) {
        self.popup.destroy();
        self.xdg_surface.destroy();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Placement {
    size: (i32, i32),
    anchor: (i32, i32),
    offset: (i32, i32),
}

fn placement(owner: &WindowState, at: (i32, i32), size: (i32, i32)) -> Placement {
    let extra = crate::titlebar::extra_height(owner);
    let wanted = (at.0, at.1 + extra);
    let anchor = (
        wanted.0.clamp(0, (owner.logical.0 - 1).max(0)),
        wanted.1.clamp(0, (owner.logical.1 + extra - 1).max(0)),
    );
    Placement {
        size: (size.0.max(1), size.1.max(1)),
        anchor,
        offset: (wanted.0 - anchor.0, wanted.1 - anchor.1),
    }
}

fn positioner(wm_base: &XdgWmBase, qh: &QueueHandle<Shell>, placement: Placement) -> XdgPositioner {
    let positioner = wm_base.create_positioner(qh, ());
    positioner.set_size(placement.size.0, placement.size.1);
    positioner.set_anchor_rect(placement.anchor.0, placement.anchor.1, 1, 1);
    positioner.set_anchor(Anchor::TopLeft);
    positioner.set_gravity(Gravity::BottomRight);
    positioner.set_offset(placement.offset.0, placement.offset.1);
    positioner
        .set_constraint_adjustment(ConstraintAdjustment::SlideX | ConstraintAdjustment::SlideY);
    positioner
}

fn owner_of<'a>(shell: &'a Shell, window: &WindowState) -> Option<&'a WindowState> {
    window
        .spec
        .owner
        .and_then(|owner| shell.windows.get(&owner))
        .filter(|owner| owner.role.xdg_surface().is_some())
}

pub(crate) fn open(shell: &Shell, wm_base: &XdgWmBase, id: WindowId) -> Option<Box<Popup>> {
    let window = shell.windows.get(&id)?;
    let at = window.spec.popup_at?;
    let owner = owner_of(shell, window)?;
    let xdg_surface = wm_base.get_xdg_surface(&window.core.surface, &shell.qh, id);
    let positioner = positioner(wm_base, &shell.qh, placement(owner, at, window.logical));
    let popup = xdg_surface.get_popup(owner.role.xdg_surface(), &positioner, &shell.qh, id);
    positioner.destroy();
    Some(Box::new(Popup {
        xdg_surface,
        popup,
        handshake: Handshake::AwaitingFirstConfigure,
        size: None,
    }))
}

pub(crate) fn reposition(shell: &Shell, id: WindowId) -> Result<(), Unsupported> {
    let Some(window) = shell.windows.get(&id) else {
        return Ok(());
    };
    let Some(at) = window.spec.popup_at else {
        return Err(Unsupported::Position);
    };
    let Role::Popup(popup) = &window.role else {
        return Ok(());
    };
    match (&shell.globals.wm_base, owner_of(shell, window)) {
        (Some(wm_base), Some(owner)) if popup.popup.version() >= 3 => {
            let positioner = positioner(wm_base, &shell.qh, placement(owner, at, window.logical));
            popup.popup.reposition(&positioner, 0);
            positioner.destroy();
            Ok(())
        }
        _ => Err(Unsupported::Reposition),
    }
}

pub(crate) fn configured(window: &mut WindowState, serial: u32) {
    if let Role::Popup(popup) = &mut window.role {
        popup.xdg_surface.ack_configure(serial);
        popup.handshake = Handshake::Configured;
        if let Some(size) = popup.size.take() {
            window.logical = size;
            window.restore = size;
        }
    }
}

pub(crate) fn dismiss_owned(shell: &mut Shell, owner: WindowId) {
    let owned: Vec<WindowId> = shell
        .windows
        .values()
        .filter(|window| window.spec.owner == Some(owner) && matches!(window.role, Role::Popup(_)))
        .map(|window| window.id)
        .collect();
    for id in owned {
        dismiss(shell, id);
    }
}

fn dismiss(shell: &mut Shell, id: WindowId) {
    crate::toplevel::unmap(shell, id);
    emit(id, ShellEvent::CloseRequested);
}

impl Dispatch<XdgPopup, WindowId> for Shell {
    fn event(
        state: &mut Self,
        _: &XdgPopup,
        event: xdg_popup::Event,
        id: &WindowId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_popup::Event::Configure { width, height, .. } => {
                if let Some(window) = state.windows.get_mut(id)
                    && let Role::Popup(popup) = &mut window.role
                {
                    popup.size = (width > 0 && height > 0).then_some((width, height));
                }
            }
            xdg_popup::Event::PopupDone => dismiss(state, *id),
            _ => {}
        }
    }
}

delegate_noop!(Shell: XdgPositioner);

impl Window {
    pub fn open_popup(self, placement: &PopupPlacement) -> Result<Window, ShellError> {
        let mapped = state::window(self.id(), |window| window.role.xdg_surface().is_some());
        if mapped != Some(true) {
            return Err(ShellError::Wayland(
                "xdg_surface.get_popup",
                format!("owner {} is not mapped", self.id().raw()),
            ));
        }
        let frame = placement.frame;
        Window::create(&WindowOptions {
            position: Some((frame.x.round() as i32, frame.y.round() as i32)),
            owner: Some(self.id()),
            ..WindowOptions::popup(placement)
        })
    }

    pub fn place_popup(self, owner: Window, placement: &PopupPlacement) -> Result<(), ShellError> {
        let frame = placement.frame;
        let at = (frame.x.round() as i32, frame.y.round() as i32);
        let size = (
            frame.w.round().max(1.0) as i32,
            frame.h.round().max(1.0) as i32,
        );
        state::with(|shell| {
            let id = self.id();
            let window = shell
                .windows
                .get_mut(&id)
                .expect("invariant: the host owns the open popup");
            assert_eq!(
                window.spec.owner,
                Some(owner.id()),
                "invariant: a popup cannot change owners"
            );
            if window.spec.popup_at == Some(at) && window.logical == size {
                return Ok(());
            }
            window.spec.popup_at = Some(at);
            window.logical = size;
            window.restore = size;
            reposition(shell, id).map_err(|error| {
                ShellError::Wayland(
                    "xdg_popup.reposition",
                    format!("popup {} of owner {}: {error}", id.raw(), owner.id().raw()),
                )
            })?;
            crate::toplevel::announce(shell, id);
            Ok(())
        })
    }
}
