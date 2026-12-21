use super::pointer::{activate_control, Part};
use crate::chrome::{self, Hit};
use crate::state::Shell;
use aqua_protocol::{CaptionControl, WindowId};

pub(super) fn hit(shell: &Shell, window: WindowId, part: Part, at: (f64, f64)) -> Hit {
    shell
        .windows
        .get(&window)
        .map_or(Hit::Client, |state| match part {
            Part::Content => chrome::hit(state, at),
            Part::Titlebar => crate::titlebar::hit(state, at),
        })
}

pub(super) fn press(
    shell: &mut Shell,
    window: WindowId,
    hit: Hit,
    serial: u32,
) -> Option<CaptionControl> {
    let seat = shell.globals.seat.as_ref().map(|(_, seat)| seat.clone());
    let toplevel = shell
        .windows
        .get(&window)
        .and_then(|state| state.role.toplevel())
        .map(|toplevel| toplevel.toplevel.clone());
    match (hit, seat, toplevel) {
        (Hit::Control(control), ..) => {
            crate::titlebar::set_pressed(shell, window, Some(control));
            return Some(control);
        }
        (Hit::Edge(edge), Some(seat), Some(toplevel)) => toplevel.resize(&seat, serial, edge),
        (Hit::Caption, Some(seat), Some(toplevel)) => toplevel._move(&seat, serial),
        (Hit::Edge(_) | Hit::Caption | Hit::Client, ..) => {}
    }
    None
}

pub(super) fn release(shell: &mut Shell, window: WindowId, control: CaptionControl, over: Hit) {
    crate::titlebar::set_pressed(shell, window, None);
    if over == Hit::Control(control) {
        activate_control(shell, window, control);
    }
}
