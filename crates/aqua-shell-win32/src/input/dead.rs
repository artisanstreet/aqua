use super::{EndKey, KeyResponse};
use crate::state;
use aqua_core::ImeEvent as Composition;
use aqua_protocol::{ImeBackend, ImeCommand, ImeEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, ToUnicodeEx, VK_SPACE};

pub(crate) fn finish_key(hwnd: isize, end: EndKey) -> Option<Composition> {
    let event = state::window(hwnd, |window| window.text.finish(end))??;
    clear_keyboard_accent();
    Some(event)
}

fn clear_keyboard_accent() {
    let mut discarded = [0u16; 8];
    unsafe {
        ToUnicodeEx(
            u32::from(VK_SPACE.0),
            0,
            &[0; 256],
            &mut discarded,
            0,
            Some(GetKeyboardLayout(0)),
        );
    }
}

struct DeadKeyIme<B> {
    hwnd: isize,
    backend: B,
    events: Vec<ImeEvent>,
}

pub fn with_dead_keys<B: ImeBackend>(hwnd: isize, backend: B) -> impl ImeBackend<Error = B::Error> {
    DeadKeyIme {
        hwnd,
        backend,
        events: Vec::new(),
    }
}

impl<B: ImeBackend> ImeBackend for DeadKeyIme<B> {
    type Error = B::Error;

    fn command(&mut self, command: ImeCommand) -> Result<(), B::Error> {
        match state::window(self.hwnd, |window| window.text.command(&command)) {
            Some(KeyResponse::End(event)) => {
                clear_keyboard_accent();
                self.events.push(ImeEvent::Composition(event));
                return Ok(());
            }
            Some(KeyResponse::Reset) => clear_keyboard_accent(),
            Some(KeyResponse::Forward) | None => {}
        }
        self.backend.command(command)
    }

    fn drain(&mut self, out: &mut Vec<ImeEvent>) {
        self.backend.drain(out);
        out.append(&mut self.events);
    }
}
