use crate::pointer::{Device, PenAxes, TouchAxes};
use aqua_core::PointerDetail;
use std::cell::RefCell;
use windows::Win32::UI::Input::Pointer::{
    GetPointerInfo, GetPointerPenInfo, GetPointerTouchInfo, GetPointerType, POINTER_INFO,
    POINTER_PEN_INFO, POINTER_TOUCH_INFO,
};
use windows::Win32::UI::WindowsAndMessaging::POINTER_INPUT_TYPE;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub device: Device,
    pub flags: u32,
    pub pen_flags: u32,
    pub screen: (i32, i32),
    pub detail: PointerDetail,
}

pub trait PointerSource: 'static {
    fn read(&mut self, id: u32) -> Option<Reading>;
}

thread_local! {
    static SOURCE: RefCell<Option<Box<dyn PointerSource>>> = const { RefCell::new(None) };
}

pub fn set_pointer_source(source: impl PointerSource) {
    SOURCE.with(|slot| *slot.borrow_mut() = Some(Box::new(source)));
}

pub fn clear_pointer_source() {
    SOURCE.with(|slot| *slot.borrow_mut() = None);
}

pub(crate) fn kind_of(id: u32) -> Option<Device> {
    let injected = SOURCE.with(|slot| {
        slot.borrow_mut()
            .as_mut()
            .map(|source| source.read(id).map(|reading| reading.device))
    });
    match injected {
        Some(kind) => kind,
        None => {
            let mut kind = POINTER_INPUT_TYPE::default();
            unsafe { GetPointerType(id, &mut kind) }.ok()?;
            Device::from_pointer_type(kind.0)
        }
    }
}

fn read_pen(id: u32) -> (u32, PointerDetail) {
    let mut pen = POINTER_PEN_INFO::default();
    match unsafe { GetPointerPenInfo(id, &mut pen) } {
        Ok(()) => (
            pen.penFlags,
            PenAxes {
                mask: pen.penMask,
                pressure: pen.pressure,
                rotation: pen.rotation,
                tilt: (pen.tiltX, pen.tiltY),
            }
            .detail(),
        ),
        Err(error) => {
            eprintln!("aqua: pen {id} reported no pen state: {error}");
            (0, PointerDetail::NOT_REPORTED)
        }
    }
}

fn read_touch(id: u32) -> PointerDetail {
    let mut touch = POINTER_TOUCH_INFO::default();
    match unsafe { GetPointerTouchInfo(id, &mut touch) } {
        Ok(()) => TouchAxes {
            mask: touch.touchMask,
            pressure: touch.pressure,
            contact: (
                touch.rcContact.right - touch.rcContact.left,
                touch.rcContact.bottom - touch.rcContact.top,
            ),
        }
        .detail(),
        Err(error) => {
            eprintln!("aqua: touch {id} reported no contact state: {error}");
            PointerDetail::NOT_REPORTED
        }
    }
}

pub(crate) fn read(id: u32, device: Device) -> Option<Reading> {
    let injected = SOURCE.with(|slot| slot.borrow_mut().as_mut().map(|source| source.read(id)));
    match injected {
        Some(reading) => reading,
        None => {
            let mut info = POINTER_INFO::default();
            unsafe { GetPointerInfo(id, &mut info) }.ok()?;
            let (pen_flags, detail) = match device {
                Device::Pen => read_pen(id),
                Device::Touch => (0, read_touch(id)),
            };
            Some(Reading {
                device,
                flags: info.pointerFlags.0,
                pen_flags,
                screen: (info.ptPixelLocation.x, info.ptPixelLocation.y),
                detail,
            })
        }
    }
}
