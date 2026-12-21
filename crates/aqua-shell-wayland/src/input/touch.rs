use crate::chrome::Hit;
use crate::looping::emit;
use crate::state::Shell;
use crate::titlebar::Decoration;
use aqua_core::{InputEvent, Point, PointerButton, PointerDetail, PointerEvent, PointerKind};
use aqua_protocol::{CaptionControl, WindowId};
use aqua_shell::ShellEvent;
use std::collections::HashMap;
use wayland_client::protocol::wl_touch::{self, WlTouch};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};

#[derive(Debug, Clone, Copy, PartialEq)]
struct Contact {
    window: WindowId,
    at: (f64, f64),
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Armed {
    contact: i32,
    window: WindowId,
    control: CaptionControl,
    at: (f64, f64),
}

pub(crate) struct Touch {
    proxy: WlTouch,
    contacts: HashMap<i32, Contact>,
    armed: Option<Armed>,
}

fn contact_id(id: i32) -> u64 {
    u64::from(id.unsigned_abs()) + 1
}

fn event(id: i32, contact: Contact, buttons: u8) -> PointerEvent {
    PointerEvent {
        contact: contact_id(id),
        kind: PointerKind::Touch,
        position: Point::new(contact.at.0 as f32, contact.at.1 as f32),
        buttons,
        detail: PointerDetail::NOT_REPORTED,
    }
}

impl Touch {
    pub(crate) fn new(proxy: WlTouch) -> Self {
        Self {
            proxy,
            contacts: HashMap::new(),
            armed: None,
        }
    }

    pub(crate) fn forget(&mut self, window: WindowId) {
        self.contacts.retain(|_, contact| contact.window != window);
        self.armed = self.armed.filter(|armed| armed.window != window);
    }

    fn down(&mut self, window: WindowId, id: i32, at: (f64, f64)) {
        let contact = Contact { window, at };
        self.contacts.insert(id, contact);
        emit(
            window,
            ShellEvent::Input(InputEvent::PointerDown(
                event(id, contact, 1),
                PointerButton::Primary,
            )),
        );
    }

    fn up(&mut self, id: i32) {
        if let Some(contact) = self.contacts.remove(&id) {
            emit(
                contact.window,
                ShellEvent::Input(InputEvent::PointerUp(
                    event(id, contact, 0),
                    PointerButton::Primary,
                )),
            );
        }
    }

    fn moved(&mut self, id: i32, at: (f64, f64)) {
        if let Some(contact) = self.contacts.get_mut(&id) {
            contact.at = at;
            let contact = *contact;
            emit(
                contact.window,
                ShellEvent::Input(InputEvent::PointerMove(event(id, contact, 1))),
            );
        }
    }

    fn cancel(&mut self) {
        for (id, contact) in self.contacts.drain() {
            emit(
                contact.window,
                ShellEvent::Input(InputEvent::PointerCancel {
                    contact: contact_id(id),
                }),
            );
        }
    }
}

impl Drop for Touch {
    fn drop(&mut self) {
        if self.proxy.version() >= 3 {
            self.proxy.release();
        }
    }
}

fn titlebar_down(shell: &mut Shell, window: WindowId, contact: i32, serial: u32, at: (f64, f64)) {
    let seat = shell.globals.seat.as_ref().map(|(_, seat)| seat.clone());
    let Some(state) = shell.windows.get(&window) else {
        return;
    };
    let hit = crate::titlebar::hit(state, at);
    let toplevel = state
        .role
        .toplevel()
        .map(|toplevel| toplevel.toplevel.clone());
    match (hit, seat, toplevel) {
        (Hit::Control(control), ..) => {
            if let Some(touch) = shell.seat.touch.as_mut() {
                touch.armed = Some(Armed {
                    contact,
                    window,
                    control,
                    at,
                });
            }
            crate::titlebar::set_pressed(shell, window, Some(control));
        }
        (Hit::Edge(edge), Some(seat), Some(toplevel)) => toplevel.resize(&seat, serial, edge),
        (Hit::Caption, Some(seat), Some(toplevel)) => toplevel._move(&seat, serial),
        (Hit::Edge(_) | Hit::Caption | Hit::Client, ..) => {}
    }
}

fn titlebar_up(shell: &mut Shell, armed: Armed) {
    crate::titlebar::set_pressed(shell, armed.window, None);
    let still_over = shell.windows.get(&armed.window).is_some_and(|window| {
        crate::titlebar::hit(window, armed.at) == Hit::Control(armed.control)
    });
    if still_over {
        super::pointer::activate_control(shell, armed.window, armed.control);
    }
}

impl Dispatch<WlTouch, ()> for Shell {
    fn event(
        state: &mut Self,
        _: &WlTouch,
        event: wl_touch::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(touch) = state.seat.touch.as_mut() else {
            return;
        };
        match event {
            wl_touch::Event::Down {
                serial,
                surface,
                id,
                x,
                y,
                ..
            } => {
                state.seat.serial = Some(serial);
                match (
                    surface.data::<WindowId>().copied(),
                    surface.data::<Decoration>().copied(),
                ) {
                    (Some(window), _) => {
                        touch.down(window, id, (x, y));
                        state.seat.interacted = Some(window);
                    }
                    (None, Some(Decoration(window))) => {
                        state.seat.interacted = Some(window);
                        titlebar_down(state, window, id, serial, (x, y));
                    }
                    (None, None) => {}
                }
            }
            wl_touch::Event::Up { id, .. } => {
                match touch.armed.take_if(|armed| armed.contact == id) {
                    Some(armed) => titlebar_up(state, armed),
                    None => touch.up(id),
                }
            }
            wl_touch::Event::Motion { id, x, y, .. } => match touch.armed.as_mut() {
                Some(armed) if armed.contact == id => armed.at = (x, y),
                _ => touch.moved(id, (x, y)),
            },
            wl_touch::Event::Cancel => {
                let armed = touch.armed.take();
                touch.cancel();
                if let Some(armed) = armed {
                    crate::titlebar::set_pressed(state, armed.window, None);
                }
            }
            _ => {}
        }
    }
}
