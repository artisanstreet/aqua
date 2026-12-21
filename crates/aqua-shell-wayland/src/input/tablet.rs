use super::caption;
use super::pen::{input, Action, Change, Pen, Press, Step, Target};
use super::pointer::Part;
use crate::chrome::Hit;
use crate::looping::emit;
use crate::state::Shell;
use crate::titlebar::Decoration;
use aqua_core::{CursorIcon, InputEvent, PointerKind};
use aqua_protocol::{CaptionControl, WindowId};
use aqua_shell::ShellEvent;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{
    delegate_noop, event_created_child, Connection, Dispatch, Proxy, QueueHandle, WEnum,
};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::WpCursorShapeDeviceV1;
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_manager_v2::ZwpTabletManagerV2;
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_pad_group_v2::{
    self, ZwpTabletPadGroupV2,
};
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_pad_ring_v2::ZwpTabletPadRingV2;
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_pad_strip_v2::ZwpTabletPadStripV2;
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_pad_v2::{self, ZwpTabletPadV2};
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_seat_v2::{self, ZwpTabletSeatV2};
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_tool_v2::{
    self, ButtonState, Type, ZwpTabletToolV2,
};
use wayland_protocols::wp::tablet::zv2::client::zwp_tablet_v2::{self, ZwpTabletV2};

const FIRST_CONTACT: u64 = 1 << 32;
const BTN_STYLUS: u32 = 0x14b;
const BTN_STYLUS2: u32 = 0x14c;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grip {
    Content,
    Handed,
    Control(CaptionControl),
}

struct Tool {
    proxy: ZwpTabletToolV2,
    shape: Option<WpCursorShapeDeviceV1>,
    shown: Option<CursorIcon>,
    pen: Pen,
    grip: Grip,
}

impl Drop for Tool {
    fn drop(&mut self) {
        if let Some(shape) = self.shape.take() {
            shape.destroy();
        }
        self.proxy.destroy();
    }
}

pub(crate) struct Tablet {
    seat: ZwpTabletSeatV2,
    tools: Vec<Tool>,
    next: u64,
}

impl Drop for Tablet {
    fn drop(&mut self) {
        self.tools.clear();
        self.seat.destroy();
    }
}

impl Tablet {
    pub(super) fn new(
        manager: &ZwpTabletManagerV2,
        seat: &WlSeat,
        qh: &QueueHandle<Shell>,
    ) -> Tablet {
        Tablet {
            seat: manager.get_tablet_seat(seat, qh, ()),
            tools: Vec::new(),
            next: FIRST_CONTACT,
        }
    }

    pub(super) fn forget(&mut self, window: WindowId) {
        self.tools
            .iter_mut()
            .filter(|tool| tool.pen.window() == Some(window))
            .for_each(|tool| {
                tool.pen.forget();
                tool.grip = Grip::Content;
            });
    }

    fn tool(&mut self, proxy: &ZwpTabletToolV2) -> Option<&mut Tool> {
        self.tools.iter_mut().find(|tool| tool.proxy == *proxy)
    }
}

fn tool<'a>(shell: &'a mut Shell, proxy: &ZwpTabletToolV2) -> Option<&'a mut Tool> {
    shell
        .seat
        .tablet
        .as_mut()
        .and_then(|tablet| tablet.tool(proxy))
}

fn show_cursor(shell: &mut Shell, proxy: &ZwpTabletToolV2, step: Step, hit: Hit) {
    let client = shell
        .windows
        .get(&step.target.window)
        .map_or(CursorIcon::Default, |window| window.cursor);
    let wanted = hit.cursor(client);
    let Some(tool) = tool(shell, proxy).filter(|tool| tool.shown != Some(wanted)) else {
        return;
    };
    match (crate::cursor::shape(wanted), &tool.shape) {
        (Some(shape), Some(device)) => device.set_shape(step.target.serial, shape),
        (None, _) => tool.proxy.set_cursor(step.target.serial, None, 0, 0),
        (Some(_), None) => {}
    }
    tool.shown = Some(wanted);
}

fn perform(shell: &mut Shell, proxy: &ZwpTabletToolV2, step: Step) {
    let Target { window, part, .. } = step.target;
    let hit = caption::hit(shell, window, part, step.at);
    let Some((grip, contact)) = tool(shell, proxy).map(|tool| (tool.grip, tool.pen.contact)) else {
        return;
    };
    let content = part == Part::Content;
    let forward = |action| {
        if let Some(event) = input(action) {
            emit(window, ShellEvent::Input(event));
        }
    };
    let next = match (step.action, grip) {
        (Action::Entered, _) => {
            if let Some(tool) = tool(shell, proxy) {
                tool.shown = None;
            }
            if content {
                emit(window, ShellEvent::PointerEntered);
            }
            Grip::Content
        }
        (Action::Moved(_), _) => {
            show_cursor(shell, proxy, step, hit);
            if !content {
                crate::titlebar::set_hover(shell, window, hit.hover());
            } else if grip == Grip::Content {
                forward(step.action);
            }
            grip
        }
        (
            Action::Down {
                event,
                press,
                serial,
            },
            Grip::Content,
        ) => {
            shell.seat.serial = Some(serial);
            shell.seat.interacted = Some(window);
            let first = event.buttons.count_ones() == 1;
            match (hit == Hit::Client || !first, press) {
                (true, _) => {
                    forward(step.action);
                    Grip::Content
                }
                (false, Press::Tip) => {
                    caption::press(shell, window, hit, serial).map_or(Grip::Handed, Grip::Control)
                }
                (false, _) => Grip::Handed,
            }
        }
        (Action::Up { .. }, Grip::Content) => {
            forward(step.action);
            Grip::Content
        }
        (Action::Up { event, .. }, held) => {
            if let Grip::Control(control) = held {
                caption::release(shell, window, control, hit);
            }
            match event.buttons {
                0 => Grip::Content,
                _ => Grip::Handed,
            }
        }
        (Action::Down { .. }, held) => held,
        (Action::Left { pressed }, held) => {
            match (content, held) {
                (true, Grip::Content) if pressed => emit(
                    window,
                    ShellEvent::Input(InputEvent::PointerCancel { contact }),
                ),
                (false, _) => {
                    crate::titlebar::set_hover(shell, window, None);
                    crate::titlebar::set_pressed(shell, window, None);
                }
                _ => {}
            }
            if content {
                emit(window, ShellEvent::PointerLeft);
            }
            Grip::Content
        }
    };
    if let Some(tool) = tool(shell, proxy) {
        tool.grip = next;
    }
}

fn frame(shell: &mut Shell, proxy: &ZwpTabletToolV2) {
    let steps = tool(shell, proxy)
        .map(|tool| tool.pen.frame())
        .unwrap_or_default();
    for step in steps {
        perform(shell, proxy, step);
    }
}

pub(super) fn attach(shell: &mut Shell, qh: &QueueHandle<Shell>) {
    if let (Some(manager), Some((_, seat)), None) = (
        &shell.globals.tablets,
        &shell.globals.seat,
        &shell.seat.tablet,
    ) {
        shell.seat.tablet = Some(Tablet::new(manager, seat, qh));
    }
}

fn press_of(button: u32) -> Option<Press> {
    match button {
        BTN_STYLUS => Some(Press::LowerButton),
        BTN_STYLUS2 => Some(Press::UpperButton),
        _ => None,
    }
}

impl Dispatch<ZwpTabletSeatV2, ()> for Shell {
    fn event(
        state: &mut Self,
        _: &ZwpTabletSeatV2,
        event: zwp_tablet_seat_v2::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let zwp_tablet_seat_v2::Event::ToolAdded { id } = event {
            let shape = state
                .globals
                .cursor_shape
                .as_ref()
                .map(|manager| manager.get_tablet_tool_v2(&id, qh, ()));
            if let Some(tablet) = state.seat.tablet.as_mut() {
                let pen = Pen::new(tablet.next);
                tablet.next += 1;
                tablet.tools.push(Tool {
                    proxy: id,
                    shape,
                    shown: None,
                    pen,
                    grip: Grip::Content,
                });
            }
        }
    }

    event_created_child!(Shell, ZwpTabletSeatV2, [
        zwp_tablet_seat_v2::EVT_TABLET_ADDED_OPCODE => (ZwpTabletV2, ()),
        zwp_tablet_seat_v2::EVT_TOOL_ADDED_OPCODE => (ZwpTabletToolV2, ()),
        zwp_tablet_seat_v2::EVT_PAD_ADDED_OPCODE => (ZwpTabletPadV2, ()),
    ]);
}

impl Dispatch<ZwpTabletToolV2, ()> for Shell {
    fn event(
        state: &mut Self,
        proxy: &ZwpTabletToolV2,
        event: zwp_tablet_tool_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_tablet_tool_v2::Event;
        let change = match event {
            Event::Type {
                tool_type: WEnum::Value(Type::Mouse | Type::Lens),
            } => {
                if let Some(tool) = tool(state, proxy) {
                    tool.pen.kind = PointerKind::Mouse;
                }
                return;
            }
            Event::Removed => {
                if let Some(tool) = tool(state, proxy) {
                    tool.pen.note(Change::Away);
                }
                frame(state, proxy);
                if let Some(tablet) = state.seat.tablet.as_mut() {
                    tablet.tools.retain(|tool| tool.proxy != *proxy);
                }
                return;
            }
            Event::Frame { .. } => {
                frame(state, proxy);
                return;
            }
            Event::ProximityIn {
                serial, surface, ..
            } => surface
                .data::<WindowId>()
                .map(|window| (*window, Part::Content))
                .or_else(|| {
                    surface
                        .data::<Decoration>()
                        .map(|decoration| (decoration.0, Part::Titlebar))
                })
                .map(|(window, part)| {
                    Change::Near(Target {
                        window,
                        part,
                        serial,
                    })
                }),
            Event::ProximityOut => Some(Change::Away),
            Event::Motion { x, y } => Some(Change::At(x, y)),
            Event::Pressure { pressure } => Some(Change::Pressure(pressure)),
            Event::Tilt { tilt_x, tilt_y } => Some(Change::Tilt(tilt_x, tilt_y)),
            Event::Rotation { degrees } => Some(Change::Rotation(degrees)),
            Event::Slider { position } => Some(Change::Slider(position)),
            Event::Down { serial } => Some(Change::Down {
                press: Press::Tip,
                serial,
            }),
            Event::Up => Some(Change::Up(Press::Tip)),
            Event::Button {
                serial,
                button,
                state: WEnum::Value(pressed),
            } => press_of(button).map(|press| match pressed {
                ButtonState::Pressed => Change::Down { press, serial },
                _ => Change::Up(press),
            }),
            _ => None,
        };
        if let (Some(change), Some(tool)) = (change, tool(state, proxy)) {
            tool.pen.note(change);
        }
    }
}

impl Dispatch<ZwpTabletV2, ()> for Shell {
    fn event(
        _: &mut Self,
        tablet: &ZwpTabletV2,
        event: zwp_tablet_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_tablet_v2::Event::Removed = event {
            tablet.destroy();
        }
    }
}

impl Dispatch<ZwpTabletPadV2, ()> for Shell {
    fn event(
        _: &mut Self,
        pad: &ZwpTabletPadV2,
        event: zwp_tablet_pad_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_tablet_pad_v2::Event::Removed = event {
            pad.destroy();
        }
    }

    event_created_child!(Shell, ZwpTabletPadV2, [
        zwp_tablet_pad_v2::EVT_GROUP_OPCODE => (ZwpTabletPadGroupV2, ()),
    ]);
}

impl Dispatch<ZwpTabletPadGroupV2, ()> for Shell {
    fn event(
        _: &mut Self,
        _: &ZwpTabletPadGroupV2,
        _: zwp_tablet_pad_group_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    event_created_child!(Shell, ZwpTabletPadGroupV2, [
        zwp_tablet_pad_group_v2::EVT_RING_OPCODE => (ZwpTabletPadRingV2, ()),
        zwp_tablet_pad_group_v2::EVT_STRIP_OPCODE => (ZwpTabletPadStripV2, ()),
    ]);
}

delegate_noop!(Shell: ZwpTabletManagerV2);
delegate_noop!(Shell: ignore ZwpTabletPadRingV2);
delegate_noop!(Shell: ignore ZwpTabletPadStripV2);
