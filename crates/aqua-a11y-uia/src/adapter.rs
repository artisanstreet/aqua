use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use accesskit_windows::{Adapter, SubclassingAdapter, HWND, LPARAM, WPARAM};
use aqua_protocol::{A11yActionRequest, AccessTreeUpdate};
use windows::Win32::UI::Accessibility::UiaReturnRawElementProvider;
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindowVisible, WM_DESTROY, WM_ENTERMENULOOP, WM_ENTERSIZEMOVE, WM_EXITMENULOOP,
    WM_EXITSIZEMOVE, WM_GETOBJECT, WM_KILLFOCUS, WM_SETFOCUS,
};

use aqua_a11y::{A11yBridge, BridgeActionHandler, BridgeActivationHandler, Connection, WakeFn};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachError {
    WindowAlreadyVisible,
}

struct Routed {
    hwnd: HWND,
    adapter: Adapter,
    bridge: Arc<A11yBridge>,
}

impl Drop for Routed {
    fn drop(&mut self) {
        if self.bridge.connection() == Connection::Connected {
            unsafe {
                UiaReturnRawElementProvider(self.hwnd, WPARAM(0), LPARAM(0), None);
            }
            self.bridge.deactivate();
        }
    }
}

type Session = RefCell<Option<Routed>>;

enum Backend {
    Subclassed(SubclassingAdapter),
    Routed(Rc<Session>),
}

pub struct UiaRouter {
    routed: Weak<Session>,
}

impl UiaRouter {
    pub fn retired(&self) -> bool {
        self.routed
            .upgrade()
            .is_none_or(|session| session.borrow().is_none())
    }

    pub fn handle(&self, message: u32, wparam: usize, lparam: isize) -> Option<isize> {
        let routed = self.routed.upgrade()?;
        match message {
            WM_GETOBJECT => {
                let result = {
                    let mut state = routed.borrow_mut();
                    let state = state.as_mut()?;
                    let mut activation = BridgeActivationHandler::new(state.bridge.clone());
                    state.adapter.handle_wm_getobject(
                        WPARAM(wparam),
                        LPARAM(lparam),
                        &mut activation,
                    )
                };
                result.map(|result| {
                    let result: accesskit_windows::LRESULT = result.into();
                    result.0
                })
            }
            WM_DESTROY => {
                let retired = routed.borrow_mut().take();
                drop(retired);
                None
            }
            WM_SETFOCUS | WM_EXITMENULOOP | WM_EXITSIZEMOVE => {
                Self::focus(&routed, true);
                None
            }
            WM_KILLFOCUS | WM_ENTERMENULOOP | WM_ENTERSIZEMOVE => {
                Self::focus(&routed, false);
                None
            }
            _ => None,
        }
    }

    fn focus(routed: &Session, focused: bool) {
        let events = routed
            .borrow_mut()
            .as_mut()
            .and_then(|state| state.adapter.update_window_focus_state(focused));
        if let Some(events) = events {
            events.raise();
        }
    }
}

pub struct UiaAdapter {
    backend: Backend,
    bridge: Arc<A11yBridge>,
}

impl UiaAdapter {
    fn checked(hwnd: isize) -> Result<HWND, AttachError> {
        let hwnd = HWND(hwnd as *mut core::ffi::c_void);
        match unsafe { IsWindowVisible(hwnd) }.as_bool() {
            true => Err(AttachError::WindowAlreadyVisible),
            false => Ok(hwnd),
        }
    }

    pub fn attach(hwnd: isize, waker: WakeFn) -> Result<Self, AttachError> {
        let hwnd = Self::checked(hwnd)?;
        let bridge = A11yBridge::new(waker);
        let adapter = SubclassingAdapter::new(
            hwnd,
            BridgeActivationHandler::new(bridge.clone()),
            BridgeActionHandler::new(bridge.clone()),
        );
        Ok(Self {
            backend: Backend::Subclassed(adapter),
            bridge,
        })
    }

    pub fn attach_routed(hwnd: isize, waker: WakeFn) -> Result<(Self, UiaRouter), AttachError> {
        let hwnd = Self::checked(hwnd)?;
        let bridge = A11yBridge::new(waker);
        let routed = Rc::new(RefCell::new(Some(Routed {
            hwnd,
            adapter: Adapter::new(hwnd, false, BridgeActionHandler::new(bridge.clone())),
            bridge: bridge.clone(),
        })));
        let router = UiaRouter {
            routed: Rc::downgrade(&routed),
        };
        Ok((
            Self {
                backend: Backend::Routed(routed),
                bridge,
            },
            router,
        ))
    }

    pub fn connection(&self) -> Connection {
        self.bridge.connection()
    }

    pub fn missed_change(&self) {
        self.bridge.missed_change();
    }

    pub fn epoch(&self) -> u64 {
        self.bridge.epoch()
    }

    pub fn apply(&mut self, update: &AccessTreeUpdate) {
        let Some(snapshot) = self.bridge.snapshot(update) else {
            return;
        };
        let events = match &mut self.backend {
            Backend::Subclassed(adapter) => adapter.update_if_active(|| snapshot),
            Backend::Routed(routed) => routed
                .borrow_mut()
                .as_mut()
                .and_then(|state| state.adapter.update_if_active(|| snapshot)),
        };
        if let Some(events) = events {
            events.raise();
        }
    }

    pub fn drain_actions(&self) -> Vec<A11yActionRequest> {
        self.bridge.drain_actions()
    }
}
