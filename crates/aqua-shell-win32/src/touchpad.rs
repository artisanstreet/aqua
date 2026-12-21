use crate::event::{win32, ShellError, WindowKind};
use crate::looping::now;
use crate::manipulation::{Manipulation, Motion, Status, Transform};
use crate::state;
use crate::wndproc::hwnd_from;
use aqua_core::{InputEvent, Point, ScrollDelta};
use aqua_protocol::Instant;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;
use windows::core::{implement, Ref};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::DirectManipulation::*;
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::UI::Controls::{POINTER_DEVICE_INFO, POINTER_DEVICE_TYPE_TOUCH_PAD};
use windows::Win32::UI::Input::Pointer::{GetPointerDevices, GetPointerType};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, POINTER_INPUT_TYPE, PT_TOUCHPAD};

const EXTENT: i32 = 1000;
const CONTACT_GRACE: Duration = Duration::from_millis(500);
const FALLBACK_FRAME: Duration = Duration::from_micros(16_667);

pub(crate) enum Touchpad {
    Untried,
    Unavailable,
    Ready(Rc<Viewport>),
}

pub(crate) struct Viewport {
    hwnd: isize,
    manager: IDirectManipulationManager,
    updates: IDirectManipulationUpdateManager,
    viewport: IDirectManipulationViewport,
    subscription: u32,
    manipulation: Rc<RefCell<Manipulation>>,
    next_frame: Cell<Option<Instant>>,
    settle_by: Cell<Instant>,
}

#[implement(IDirectManipulationViewportEventHandler)]
struct Observer {
    hwnd: isize,
    manipulation: Rc<RefCell<Manipulation>>,
}

fn pointer_position(hwnd: isize) -> windows::core::Result<Point> {
    let mut at = POINT::default();
    unsafe { GetCursorPos(&mut at) }?;
    unsafe { ScreenToClient(hwnd_from(hwnd), &mut at) }.ok()?;
    let scale = state::window(hwnd, |w| w.scale).unwrap_or(1.0);
    Ok(Point::new(
        (f64::from(at.x) / scale) as f32,
        (f64::from(at.y) / scale) as f32,
    ))
}

impl Observer {
    fn emit(&self, motions: impl IntoIterator<Item = Motion>) -> windows::core::Result<()> {
        let mut motions = motions.into_iter().peekable();
        if motions.peek().is_none() {
            return Ok(());
        }
        let at = pointer_position(self.hwnd)?;
        let scale = state::window(self.hwnd, |w| w.scale).unwrap_or(1.0) as f32;
        motions.for_each(|motion| {
            let input = match motion {
                Motion::Scroll { by, phase } => InputEvent::Scroll {
                    at,
                    delta: ScrollDelta::Pixels {
                        x: by.x / scale,
                        y: by.y / scale,
                    },
                    phase,
                    source: aqua_core::ScrollSource::Fingers,
                },
                Motion::Gesture { gesture, phase } => InputEvent::Gesture { at, phase, gesture },
            };
            state::emit(self.hwnd, crate::event::ShellEvent::Input(input));
        });
        Ok(())
    }
}

impl IDirectManipulationViewportEventHandler_Impl for Observer_Impl {
    fn OnViewportStatusChanged(
        &self,
        viewport: Ref<IDirectManipulationViewport>,
        current: DIRECTMANIPULATION_STATUS,
        _: DIRECTMANIPULATION_STATUS,
    ) -> windows::core::Result<()> {
        let status = match current {
            DIRECTMANIPULATION_RUNNING => Status::Touched,
            DIRECTMANIPULATION_INERTIA => Status::Coasting,
            _ => Status::Settled,
        };
        let was_moving = self.manipulation.borrow().is_moving();
        let ended = self.manipulation.borrow_mut().status(status);
        self.emit(ended)?;
        if was_moving && current == DIRECTMANIPULATION_READY {
            let extent = EXTENT as f32;
            unsafe { viewport.ok()?.ZoomToRect(0.0, 0.0, extent, extent, false) }?;
        }
        Ok(())
    }

    fn OnViewportUpdated(&self, _: Ref<IDirectManipulationViewport>) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnContentUpdated(
        &self,
        _: Ref<IDirectManipulationViewport>,
        content: Ref<IDirectManipulationContent>,
    ) -> windows::core::Result<()> {
        let mut matrix = [0f32; 6];
        unsafe { content.ok()?.GetContentTransform(&mut matrix) }?;
        let [scale, _, _, _, x, y] = matrix;
        let motions = self
            .manipulation
            .borrow_mut()
            .moved(Transform { scale, x, y });
        self.emit(motions)
    }
}

fn touchpad_present() -> windows::core::Result<bool> {
    let mut count = 0u32;
    unsafe { GetPointerDevices(&mut count, None) }?;
    let mut devices = vec![POINTER_DEVICE_INFO::default(); count as usize];
    if devices.is_empty() {
        return Ok(false);
    }
    unsafe { GetPointerDevices(&mut count, Some(devices.as_mut_ptr())) }?;
    Ok(devices
        .iter()
        .take(count as usize)
        .any(|device| device.pointerDeviceType == POINTER_DEVICE_TYPE_TOUCH_PAD))
}

impl Viewport {
    pub(crate) fn create(hwnd: HWND) -> Result<Self, ShellError> {
        unsafe { OleInitialize(None) }.map_err(|e| win32("OleInitialize", e))?;
        let manager: IDirectManipulationManager =
            unsafe { CoCreateInstance(&DirectManipulationManager, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| win32("CoCreateInstance(DirectManipulationManager)", e))?;
        let updates: IDirectManipulationUpdateManager = unsafe { manager.GetUpdateManager() }
            .map_err(|e| win32("IDirectManipulationManager::GetUpdateManager", e))?;
        let viewport: IDirectManipulationViewport =
            unsafe { manager.CreateViewport(None, hwnd) }
                .map_err(|e| win32("IDirectManipulationManager::CreateViewport", e))?;
        let manipulation = Rc::new(RefCell::new(Manipulation::default()));
        let observer: IDirectManipulationViewportEventHandler = Observer {
            hwnd: hwnd.0 as isize,
            manipulation: manipulation.clone(),
        }
        .into();
        let configuration = DIRECTMANIPULATION_CONFIGURATION_INTERACTION
            | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_X
            | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_Y
            | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_INERTIA
            | DIRECTMANIPULATION_CONFIGURATION_RAILS_X
            | DIRECTMANIPULATION_CONFIGURATION_RAILS_Y
            | DIRECTMANIPULATION_CONFIGURATION_SCALING;
        let extent = RECT {
            left: 0,
            top: 0,
            right: EXTENT,
            bottom: EXTENT,
        };
        let enable = || unsafe {
            viewport.ActivateConfiguration(configuration)?;
            viewport.SetViewportOptions(DIRECTMANIPULATION_VIEWPORT_OPTIONS_MANUALUPDATE)?;
            let subscription = viewport.AddEventHandler(Some(hwnd), &observer)?;
            viewport.SetViewportRect(&extent)?;
            manager.Activate(hwnd)?;
            viewport.Enable()?;
            updates.Update(None)?;
            windows::core::Result::Ok(subscription)
        };
        let subscription =
            enable().map_err(|e| win32("enabling the DirectManipulation viewport", e))?;
        Ok(Self {
            hwnd: hwnd.0 as isize,
            manager,
            updates,
            viewport,
            subscription,
            manipulation,
            next_frame: Cell::new(None),
            settle_by: Cell::new(now()),
        })
    }

    fn follow(&self, pointer: u32) -> windows::core::Result<()> {
        unsafe { self.viewport.SetContact(pointer) }?;
        let current = now();
        self.next_frame.set(Some(current));
        self.settle_by.set(current + CONTACT_GRACE);
        Ok(())
    }

    fn pump(&self, current: Instant) {
        if self.next_frame.get().is_none_or(|at| at > current) {
            return;
        }
        let updated = unsafe { self.updates.Update(None) };
        let live = self.manipulation.borrow().is_moving() || current < self.settle_by.get();
        let next = match updated {
            Ok(()) if live => Some(current + self.frame()),
            Ok(()) => None,
            Err(error) => {
                eprintln!(
                    "aqua: window {:#x} stopped following the touchpad: {error}",
                    self.hwnd
                );
                None
            }
        };
        self.next_frame.set(next);
    }

    fn frame(&self) -> Duration {
        crate::Window { hwnd: self.hwnd }
            .monitor()
            .and_then(|monitor| monitor.refresh)
            .unwrap_or(FALLBACK_FRAME)
    }
}

impl Drop for Viewport {
    fn drop(&mut self) {
        let close = || unsafe {
            self.viewport.RemoveEventHandler(self.subscription)?;
            self.viewport.Abandon()?;
            self.manager.Deactivate(hwnd_from(self.hwnd))
        };
        if let Err(error) = close() {
            eprintln!(
                "aqua: window {:#x} could not close its touchpad viewport: {error}",
                self.hwnd
            );
        }
    }
}

pub(crate) fn prepare(hwnd: HWND) {
    let raw = hwnd.0 as isize;
    let untried = state::window(raw, |w| {
        w.kind == WindowKind::Normal && matches!(w.touchpad, Touchpad::Untried)
    });
    if untried != Some(true) {
        return;
    }
    let opened = touchpad_present()
        .map_err(|e| win32("GetPointerDevices", e))
        .and_then(|present| present.then(|| Viewport::create(hwnd)).transpose());
    let touchpad = match opened {
        Ok(Some(viewport)) => Touchpad::Ready(Rc::new(viewport)),
        Ok(None) => Touchpad::Untried,
        Err(error) => {
            eprintln!(
                "aqua: window {raw:#x} scrolls by wheel messages, touchpad gestures failed: {error}"
            );
            Touchpad::Unavailable
        }
    };
    state::window(raw, |w| w.touchpad = touchpad);
}

fn ready(touchpad: &Touchpad) -> Option<Rc<Viewport>> {
    match touchpad {
        Touchpad::Ready(viewport) => Some(viewport.clone()),
        Touchpad::Untried | Touchpad::Unavailable => None,
    }
}

pub(crate) fn follow(raw: isize, pointer: u32) -> bool {
    let mut kind = POINTER_INPUT_TYPE::default();
    let touchpad = unsafe { GetPointerType(pointer, &mut kind) }.is_ok() && kind == PT_TOUCHPAD;
    let viewport = state::window(raw, |w| ready(&w.touchpad)).flatten();
    match viewport.filter(|_| touchpad).map(|v| v.follow(pointer)) {
        Some(Ok(())) => true,
        Some(Err(error)) => {
            eprintln!("aqua: window {raw:#x} could not follow touchpad contact {pointer}: {error}");
            false
        }
        None => false,
    }
}

fn viewports() -> Vec<Rc<Viewport>> {
    state::with(|s| {
        s.windows
            .values()
            .filter_map(|w| ready(&w.touchpad))
            .collect()
    })
}

pub(crate) fn pump(current: Instant) {
    viewports()
        .iter()
        .for_each(|viewport| viewport.pump(current));
}

pub(crate) fn deadline() -> Option<Instant> {
    viewports()
        .iter()
        .filter_map(|viewport| viewport.next_frame.get())
        .min()
}

pub(crate) fn close(raw: isize) {
    drop(state::window(raw, |w| {
        std::mem::replace(&mut w.touchpad, Touchpad::Unavailable)
    }));
}
