use crate::state::Shell;
use aqua_core::KeyboardCapture;
use aqua_protocol::WindowId;
use wayland_client::delegate_noop;
use wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1;

pub(crate) struct Inhibitor(ZwpKeyboardShortcutsInhibitorV1);

impl Drop for Inhibitor {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

#[derive(Default)]
pub(crate) enum Capture {
    #[default]
    Released,
    Held {
        window: WindowId,
        _system_shortcuts: Option<Inhibitor>,
    },
}

impl Capture {
    pub(crate) fn holds(&self, id: WindowId) -> bool {
        matches!(self, Self::Held { window, .. } if *window == id)
    }
}

pub(crate) fn set(shell: &mut Shell, id: WindowId, capture: KeyboardCapture) {
    match capture {
        KeyboardCapture::Held if !shell.capture.holds(id) => {
            shell.capture = Capture::Released;
            let inhibitor = shell
                .globals
                .shortcuts_inhibit
                .as_ref()
                .zip(shell.globals.seat.as_ref())
                .zip(shell.windows.get(&id))
                .map(|((manager, (_, seat)), window)| {
                    Inhibitor(manager.inhibit_shortcuts(&window.core.surface, seat, &shell.qh, ()))
                });
            shell.capture = Capture::Held {
                window: id,
                _system_shortcuts: inhibitor,
            };
        }
        KeyboardCapture::Released if shell.capture.holds(id) => {
            shell.capture = Capture::Released;
        }
        KeyboardCapture::Held | KeyboardCapture::Released => {}
    }
}

delegate_noop!(Shell: ignore ZwpKeyboardShortcutsInhibitorV1);
