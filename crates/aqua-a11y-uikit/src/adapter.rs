use std::ffi::c_void;
use std::rc::Rc;
use std::sync::Arc;

use accesskit_ios::{Adapter, QueuedEvents};
use aqua_a11y::{
    A11yBridge, BridgeActionHandler, BridgeActivationHandler, BridgeDeactivationHandler,
    Connection, WakeFn,
};
use aqua_protocol::{A11yActionRequest, AccessTreeUpdate};
use aqua_shell_uikit::{AccessHooks, Window};
use objc2_foundation_legacy::CGPoint;

fn raise(events: Option<QueuedEvents>) {
    if let Some(events) = events {
        events.raise();
    }
}

struct Hooks {
    adapter: Rc<Adapter>,
}

unsafe impl AccessHooks for Hooks {
    fn is_element(&self) -> bool {
        self.adapter.is_accessibility_element()
    }

    fn elements(&self) -> *mut c_void {
        self.adapter.accessibility_elements().cast()
    }

    fn hit_test(&self, (x, y): (f64, f64)) -> *mut c_void {
        self.adapter.hit_test(CGPoint::new(x, y)).cast()
    }

    fn appeared(&self) {
        raise(self.adapter.view_did_appear());
    }
}

pub struct UiAccessAdapter {
    window: Window,
    adapter: Rc<Adapter>,
    bridge: Arc<A11yBridge>,
}

impl UiAccessAdapter {
    pub fn attach(window: Window, waker: WakeFn) -> Self {
        let view = window.view_pointer().unwrap_or_else(|| {
            panic!(
                "invariant: window {:?} has a view when accessibility attaches",
                window.id()
            )
        });
        let bridge = A11yBridge::new(waker);
        let adapter = Rc::new(unsafe {
            Adapter::new(
                view.as_ptr(),
                BridgeActivationHandler::new(bridge.clone()),
                BridgeActionHandler::new(bridge.clone()),
                BridgeDeactivationHandler::new(bridge.clone()),
            )
        });
        window.set_access_hooks(Some(Rc::new(Hooks {
            adapter: adapter.clone(),
        })));
        Self {
            window,
            adapter,
            bridge,
        }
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
        if let Some(snapshot) = self.bridge.snapshot(update) {
            raise(self.adapter.update_if_active(|| snapshot));
        }
    }

    pub fn drain_actions(&self) -> Vec<A11yActionRequest> {
        self.bridge.drain_actions()
    }
}

impl Drop for UiAccessAdapter {
    fn drop(&mut self) {
        self.window.set_access_hooks(None);
    }
}
