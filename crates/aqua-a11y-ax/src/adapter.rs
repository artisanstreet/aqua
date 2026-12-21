use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::Arc;

use accesskit_macos::{Adapter, NSPoint, QueuedEvents};
use aqua_a11y::accesskit::TreeUpdate;
use aqua_a11y::{
    A11yBridge, BridgeActionHandler, BridgeActivationHandler, Connection, Frame, WakeFn,
};
use aqua_protocol::{A11yActionRequest, AccessTreeUpdate};
use aqua_shell_appkit::{AccessHooks, Window};

struct Routed {
    adapter: Adapter,
    activation: BridgeActivationHandler,
}

type Shared = Rc<RefCell<Routed>>;

fn routed<T>(shared: &Shared, call: impl FnOnce(&mut Routed) -> T) -> T {
    let mut routed = shared
        .try_borrow_mut()
        .expect("invariant: AppKit never re-enters the accessibility adapter while it is updating");
    call(&mut routed)
}

fn raise(events: Option<QueuedEvents>) {
    if let Some(events) = events {
        events.raise();
    }
}

struct Hooks {
    shared: Shared,
}

unsafe impl AccessHooks for Hooks {
    fn children(&mut self) -> *mut c_void {
        routed(&self.shared, |routed| {
            routed.adapter.view_children(&mut routed.activation).cast()
        })
    }

    fn focused(&mut self) -> *mut c_void {
        routed(&self.shared, |routed| {
            routed.adapter.focus(&mut routed.activation).cast()
        })
    }

    fn hit_test(&mut self, screen_point: (f64, f64)) -> *mut c_void {
        let point = NSPoint::new(screen_point.0, screen_point.1);
        routed(&self.shared, |routed| {
            routed
                .adapter
                .hit_test(point, &mut routed.activation)
                .cast()
        })
    }
}

pub struct AxAdapter {
    window: Window,
    shared: Shared,
    bridge: Arc<A11yBridge>,
}

impl AxAdapter {
    pub fn attach(window: Window, waker: WakeFn) -> Self {
        let view = window.view_pointer().unwrap_or_else(|| {
            panic!(
                "invariant: window {:?} has a view when accessibility attaches",
                window.id()
            )
        });
        let bridge = A11yBridge::framed(waker, Frame::Titled);
        let adapter = unsafe {
            Adapter::new(
                view.as_ptr(),
                window.is_foreground(),
                BridgeActionHandler::new(bridge.clone()),
            )
        };
        let shared = Rc::new(RefCell::new(Routed {
            adapter,
            activation: BridgeActivationHandler::new(bridge.clone()),
        }));
        window.set_access_hooks(Some(Box::new(Hooks {
            shared: shared.clone(),
        })));
        Self {
            window,
            shared,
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

    pub fn set_window_title(&mut self, title: &str) {
        if let Some(update) = self.bridge.retitle(title) {
            self.publish(update);
        }
    }

    pub fn apply(&mut self, update: &AccessTreeUpdate) {
        if let Some(snapshot) = self.bridge.snapshot(update) {
            self.publish(snapshot);
        }
    }

    fn publish(&mut self, update: TreeUpdate) {
        let events = routed(&self.shared, |routed| {
            routed.adapter.update_if_active(|| update)
        });
        raise(events);
    }

    pub fn focus(&mut self, focused: bool) {
        let events = routed(&self.shared, |routed| {
            routed.adapter.update_view_focus_state(focused)
        });
        raise(events);
    }

    pub fn drain_actions(&self) -> Vec<A11yActionRequest> {
        self.bridge.drain_actions()
    }
}

impl Drop for AxAdapter {
    fn drop(&mut self) {
        self.window.set_access_hooks(None);
    }
}
