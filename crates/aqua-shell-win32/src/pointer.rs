use aqua_core::{
    ContactSize, InputEvent, Point, PointerButton, PointerDetail, PointerEvent, PointerKind,
    Pressure, Reading, Tilt, Twist,
};

pub const FLAG_INCONTACT: u32 = 0x0004;
pub const FLAG_CANCELED: u32 = 0x8000;
pub const FLAG_UP: u32 = 0x0004_0000;
pub const PEN_BARREL: u32 = 0x0001;
pub const PEN_ERASER: u32 = 0x0004;

pub const PEN_MASK_PRESSURE: u32 = 0x1;
pub const PEN_MASK_ROTATION: u32 = 0x2;
pub const PEN_MASK_TILT_X: u32 = 0x4;
pub const PEN_MASK_TILT_Y: u32 = 0x8;
pub const TOUCH_MASK_CONTACT_AREA: u32 = 0x1;
pub const TOUCH_MASK_PRESSURE: u32 = 0x4;
const FULL_PRESSURE: f32 = 1024.0;

pub const BUTTON_PRIMARY: u8 = 0x01;
pub const BUTTON_SECONDARY: u8 = 0x02;
pub const BUTTON_ERASER: u8 = 0x20;

const BUTTONS: [(u8, PointerButton); 3] = [
    (BUTTON_PRIMARY, PointerButton::Primary),
    (BUTTON_SECONDARY, PointerButton::Secondary),
    (BUTTON_ERASER, PointerButton::Extra(5)),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Device {
    Touch,
    Pen,
}

impl Device {
    pub fn from_pointer_type(raw: i32) -> Option<Device> {
        match raw {
            2 => Some(Device::Touch),
            3 => Some(Device::Pen),
            _ => None,
        }
    }

    fn kind(self) -> PointerKind {
        match self {
            Device::Touch => PointerKind::Touch,
            Device::Pen => PointerKind::Pen,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PenAxes {
    pub mask: u32,
    pub pressure: u32,
    pub rotation: u32,
    pub tilt: (i32, i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TouchAxes {
    pub mask: u32,
    pub pressure: u32,
    pub contact: (i32, i32),
}

fn when<T>(reported: bool, value: Option<T>) -> Reading<T> {
    match value {
        Some(value) if reported => Reading::Reported(value),
        _ => Reading::NotReported,
    }
}

fn pressure(raw: u32) -> Option<Pressure> {
    Pressure::new(raw as f32 / FULL_PRESSURE)
}

impl PenAxes {
    pub fn detail(&self) -> PointerDetail {
        let has = |bits: u32| self.mask & bits == bits;
        PointerDetail {
            pressure: when(has(PEN_MASK_PRESSURE), pressure(self.pressure)),
            tilt: when(
                has(PEN_MASK_TILT_X | PEN_MASK_TILT_Y),
                Tilt::new(self.tilt.0 as f32, self.tilt.1 as f32),
            ),
            twist: when(has(PEN_MASK_ROTATION), Twist::new(self.rotation as f32)),
            ..PointerDetail::NOT_REPORTED
        }
    }
}

impl TouchAxes {
    pub fn detail(&self) -> PointerDetail {
        let has = |bits: u32| self.mask & bits == bits;
        PointerDetail {
            pressure: when(has(TOUCH_MASK_PRESSURE), pressure(self.pressure)),
            contact_size: when(
                has(TOUCH_MASK_CONTACT_AREA),
                ContactSize::new(self.contact.0 as f32, self.contact.1 as f32),
            ),
            ..PointerDetail::NOT_REPORTED
        }
    }
}

pub fn logical_detail(physical: PointerDetail, scale: f64) -> PointerDetail {
    let contact_size = physical
        .contact_size
        .reported()
        .and_then(|size| size.scaled((1.0 / scale) as f32));
    PointerDetail {
        contact_size: when(true, contact_size),
        ..physical
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub id: u32,
    pub device: Device,
    pub flags: u32,
    pub pen_flags: u32,
    pub position: Point,
    pub detail: PointerDetail,
}

pub fn contact_id(id: u32) -> u64 {
    u64::from(id) + 1
}

pub fn button_mask(sample: &Sample) -> u8 {
    let in_contact = sample.flags & FLAG_INCONTACT != 0 && sample.flags & FLAG_UP == 0;
    let pen = sample.device == Device::Pen;
    let tip = if pen && sample.pen_flags & PEN_ERASER != 0 {
        BUTTON_ERASER
    } else {
        BUTTON_PRIMARY
    };
    let barrel = if pen && sample.pen_flags & PEN_BARREL != 0 {
        BUTTON_SECONDARY
    } else {
        0
    };
    match in_contact {
        true => tip | barrel,
        false => 0,
    }
}

pub fn translate(previous: u8, sample: &Sample) -> (Vec<InputEvent>, u8) {
    let contact = contact_id(sample.id);
    match sample.flags & FLAG_CANCELED != 0 {
        true => (vec![InputEvent::PointerCancel { contact }], 0),
        false => {
            let mask = button_mask(sample);
            let event = |buttons| PointerEvent {
                contact,
                kind: sample.device.kind(),
                position: sample.position,
                buttons,
                detail: sample.detail,
            };
            let released: Vec<u8> = BUTTONS
                .iter()
                .map(|(bit, _)| *bit)
                .filter(|bit| previous & bit != 0 && mask & bit == 0)
                .collect();
            let pressed: Vec<u8> = BUTTONS
                .iter()
                .map(|(bit, _)| *bit)
                .filter(|bit| previous & bit == 0 && mask & bit != 0)
                .collect();
            let button_of = |bit: u8| {
                BUTTONS
                    .iter()
                    .find(|(b, _)| *b == bit)
                    .map(|(_, button)| *button)
            };
            let mut held = previous;
            let mut transitions: Vec<InputEvent> = Vec::new();
            released.into_iter().for_each(|bit| {
                held &= !bit;
                transitions.extend(
                    button_of(bit).map(|button| InputEvent::PointerUp(event(held), button)),
                );
            });
            pressed.into_iter().for_each(|bit| {
                held |= bit;
                transitions.extend(
                    button_of(bit).map(|button| InputEvent::PointerDown(event(held), button)),
                );
            });
            match transitions.is_empty() {
                true => (vec![InputEvent::PointerMove(event(mask))], mask),
                false => (transitions, mask),
            }
        }
    }
}
