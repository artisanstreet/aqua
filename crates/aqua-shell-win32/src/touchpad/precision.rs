use super::{emit, frame, now, to_client};
use crate::manipulation::{Interaction, Status, Transform};
use aqua_core::Point;
use aqua_protocol::Instant;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use windows::core::{s, w, Owned, BOOL, HRESULT, PCSTR};
use windows::Win32::Foundation::{ERROR_INVALID_DATA, HWND};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::Controls::{POINTER_TYPE_INFO, POINTER_TYPE_INFO_0};
use windows::Win32::UI::Input::Pointer::{
    GetPointerInfo, SkipPointerFrameMessages, POINTER_INFO, POINTER_TOUCH_INFO,
};
use windows::Win32::UI::InteractionContext::*;
use windows::Win32::UI::WindowsAndMessaging::PT_TOUCHPAD;

type EntryPoint = unsafe extern "system" fn() -> isize;
type Register = unsafe extern "system" fn(HWND, BOOL) -> BOOL;
type History = unsafe extern "system" fn(u32, *mut u32, *mut u32, *mut POINTER_TOUCH_INFO) -> BOOL;
type Process =
    unsafe extern "system" fn(HINTERACTIONCONTEXT, u32, u32, *const POINTER_TYPE_INFO) -> HRESULT;
type Report = unsafe extern "system" fn(HWND, BOOL) -> BOOL;
const PROCESS_POINTER_FRAMES_INTERACTION_CONTEXT_2: usize = 2507;

#[derive(Clone, Copy)]
struct Api {
    register: Register,
    history: History,
    process: Process,
    report: Report,
}

impl Api {
    fn resolve() -> windows::core::Result<Option<Self>> {
        let user = unsafe { GetModuleHandleW(w!("user32.dll")) }?;
        let input = unsafe { GetModuleHandleW(w!("ninput.dll")) }?;
        let functions = unsafe {
            (
                GetProcAddress(user, s!("RegisterTouchpadCapableWindow")),
                GetProcAddress(user, s!("GetPointerFrameTouchpadInfoHistory")),
                GetProcAddress(user, s!("ReportWindowContentInertia")),
                GetProcAddress(input, s!("ProcessPointerFramesInteractionContext2")).or_else(
                    || {
                        GetProcAddress(
                            input,
                            PCSTR(PROCESS_POINTER_FRAMES_INTERACTION_CONTEXT_2 as *const u8),
                        )
                    },
                ),
            )
        };
        let (Some(register), Some(history), Some(report), Some(process)) = functions else {
            return Ok(None);
        };
        Ok(Some(Self {
            register: unsafe { std::mem::transmute::<EntryPoint, Register>(register) },
            history: unsafe { std::mem::transmute::<EntryPoint, History>(history) },
            report: unsafe { std::mem::transmute::<EntryPoint, Report>(report) },
            process: unsafe { std::mem::transmute::<EntryPoint, Process>(process) },
        }))
    }
}

pub(crate) struct Context {
    handle: Owned<HINTERACTIONCONTEXT>,
    observer: Box<Observer>,
}

struct Observer {
    api: Api,
    hwnd: HWND,
    anchor: Cell<Point>,
    movement: RefCell<Interaction>,
    next: Cell<Option<Instant>>,
}

impl Observer {
    fn inertia(&self, moving: bool) {
        if self.next.get().is_some() == moving {
            return;
        }
        let raw = self.hwnd.0 as isize;
        self.next.set(moving.then(|| now() + frame(raw)));
        if let Err(error) = unsafe { (self.api.report)(self.hwnd, moving.into()) }.ok() {
            eprintln!("aqua: window {raw:#x} could not report touchpad inertia={moving}: {error}");
        }
    }

    fn receive(&self, output: &INTERACTION_CONTEXT_OUTPUT) {
        if output.interactionId != INTERACTION_ID_MANIPULATION {
            return;
        }
        let flags = output.interactionFlags;
        let send =
            |motions: Vec<_>| emit(self.hwnd.0 as isize, self.anchor.get(), motions.into_iter());
        let mut movement = self.movement.borrow_mut();
        if flags.contains(INTERACTION_FLAG_CANCEL) {
            send(movement.cancel());
            drop(movement);
            self.inertia(false);
            return;
        }
        if flags.contains(INTERACTION_FLAG_BEGIN) {
            send(movement.status(Status::Touched));
        }
        let coasting = flags.contains(INTERACTION_FLAG_INERTIA);
        if coasting {
            send(movement.status(Status::Coasting));
        }
        let total = unsafe { output.arguments.manipulation.cumulative };
        let transform = Transform {
            scale: total.scale,
            x: total.translationX,
            y: total.translationY,
        };
        send(movement.moved(transform, total.rotation));
        let ended = flags.contains(INTERACTION_FLAG_END);
        if ended {
            send(movement.status(Status::Settled));
        }
        drop(movement);
        self.inertia(coasting && !ended);
    }
}

unsafe extern "system" fn output(client: *const c_void, data: *const INTERACTION_CONTEXT_OUTPUT) {
    let observer = unsafe { &*client.cast::<Observer>() };
    observer.receive(unsafe { &*data });
}

impl Context {
    pub(super) fn register(hwnd: HWND) -> windows::core::Result<Option<Self>> {
        let Some(api) = Api::resolve()? else {
            return Ok(None);
        };
        let observer = Box::new(Observer {
            hwnd,
            api,
            anchor: Cell::new(Point::ZERO),
            movement: RefCell::new(Interaction::default()),
            next: Cell::new(None),
        });
        let config = INTERACTION_CONTEXT_CONFIGURATION {
            interactionId: INTERACTION_ID_MANIPULATION,
            enable: INTERACTION_CONFIGURATION_FLAG_MANIPULATION
                | INTERACTION_CONFIGURATION_FLAG_MANIPULATION_TRANSLATION_X
                | INTERACTION_CONFIGURATION_FLAG_MANIPULATION_TRANSLATION_Y
                | INTERACTION_CONFIGURATION_FLAG_MANIPULATION_TRANSLATION_INERTIA
                | INTERACTION_CONFIGURATION_FLAG_MANIPULATION_RAILS_X
                | INTERACTION_CONFIGURATION_FLAG_MANIPULATION_RAILS_Y
                | INTERACTION_CONFIGURATION_FLAG_MANIPULATION_SCALING
                | INTERACTION_CONFIGURATION_FLAG_MANIPULATION_ROTATION,
        };
        let handle = unsafe { Owned::new(CreateInteractionContext()?) };
        unsafe {
            SetInteractionConfigurationInteractionContext(*handle, &[config])?;
            SetPropertyInteractionContext(
                *handle,
                INTERACTION_CONTEXT_PROPERTY_FILTER_POINTERS,
                0,
            )?;
            SetPropertyInteractionContext(
                *handle,
                INTERACTION_CONTEXT_PROPERTY_MEASUREMENT_UNITS,
                1,
            )?;
            RegisterOutputCallbackInteractionContext(
                *handle,
                Some(output),
                Some(std::ptr::from_ref(observer.as_ref()).cast()),
            )?;
            (api.register)(hwnd, true.into()).ok()?;
        }
        Ok(Some(Self { handle, observer }))
    }

    pub(super) fn process(&self, id: u32) -> windows::core::Result<bool> {
        let mut info = POINTER_INFO::default();
        if unsafe { GetPointerInfo(id, &mut info) }.is_err() || info.pointerType != PT_TOUCHPAD {
            return Ok(false);
        }
        let raw = self.observer.hwnd.0 as isize;
        self.observer
            .anchor
            .set(to_client(raw, info.ptPixelLocation)?);
        let api = self.observer.api;
        let mut frames = 0;
        let mut contacts = 0;
        unsafe { (api.history)(id, &mut frames, &mut contacts, std::ptr::null_mut()) }.ok()?;
        let size = |frames: u32, contacts: u32| {
            frames
                .checked_mul(contacts)
                .filter(|count| *count > 0)
                .map(|count| count as usize)
                .ok_or_else(|| windows::core::Error::from_hresult(ERROR_INVALID_DATA.to_hresult()))
        };
        let mut history = vec![POINTER_TOUCH_INFO::default(); size(frames, contacts)?];
        unsafe { (api.history)(id, &mut frames, &mut contacts, history.as_mut_ptr()) }.ok()?;
        let count = size(frames, contacts)?;
        if count > history.len() {
            return Err(windows::core::Error::from_hresult(
                ERROR_INVALID_DATA.to_hresult(),
            ));
        }
        let packets: Vec<_> = history[..count]
            .iter()
            .map(|entry| POINTER_TYPE_INFO {
                r#type: PT_TOUCHPAD,
                Anonymous: POINTER_TYPE_INFO_0 { touchInfo: *entry },
            })
            .collect();
        unsafe { (api.process)(*self.handle, frames, contacts, packets.as_ptr()) }.ok()?;
        if let Err(error) = unsafe { SkipPointerFrameMessages(id) } {
            eprintln!(
                "aqua: window {raw:#x} could not skip the rest of touchpad frame {id}: {error}"
            );
        }
        Ok(true)
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.observer.next.get()
    }

    pub(super) fn pump(&self, current: Instant) {
        let raw = self.observer.hwnd.0 as isize;
        self.observer.next.set(Some(current + frame(raw)));
        if let Err(error) = unsafe { ProcessInertiaInteractionContext(*self.handle) } {
            eprintln!("aqua: window {raw:#x} could not advance touchpad inertia: {error}");
            self.stop();
        }
    }

    pub(super) fn stop(&self) {
        if let Err(error) = unsafe { StopInteractionContext(*self.handle) } {
            eprintln!(
                "aqua: window {:?} could not stop touchpad input: {error}",
                self.observer.hwnd
            );
        }
        let motions = self.observer.movement.borrow_mut().cancel();
        emit(
            self.observer.hwnd.0 as isize,
            self.observer.anchor.get(),
            motions.into_iter(),
        );
        self.observer.inertia(false);
    }
}
