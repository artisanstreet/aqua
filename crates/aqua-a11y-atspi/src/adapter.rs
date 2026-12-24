use std::sync::Arc;

use accesskit_unix::Adapter;
use aqua_a11y::accesskit::Rect as AkRect;
use aqua_a11y::{
    A11yBridge, BridgeActionHandler, BridgeActivationHandler, BridgeDeactivationHandler,
    Connection, Frame, WakeFn,
};
use aqua_protocol::{A11yActionRequest, AccessTreeUpdate};

pub struct AtspiAdapter {
    adapter: Adapter,
    bridge: Arc<A11yBridge>,
}

impl AtspiAdapter {
    pub fn attach(waker: WakeFn) -> Self {
        let bridge = A11yBridge::framed(waker, Frame::Window);
        let adapter = Adapter::new(
            BridgeActivationHandler::new(bridge.clone()),
            BridgeActionHandler::new(bridge.clone()),
            BridgeDeactivationHandler::new(bridge.clone()),
        );
        Self { adapter, bridge }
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

    pub fn set_window_name(&mut self, name: &str) {
        if let Some(update) = self.bridge.retitle(name) {
            self.adapter.update_if_active(|| update);
        }
    }

    pub fn apply(&mut self, update: &AccessTreeUpdate) {
        if let Some(window) = window_bounds(update) {
            self.adapter.set_root_window_bounds(window, window);
        }
        if let Some(snapshot) = self.bridge.snapshot(update) {
            self.adapter.update_if_active(|| snapshot);
        }
    }

    pub fn focus(&mut self, focused: bool) {
        self.adapter.update_window_focus_state(focused);
    }

    pub fn drain_actions(&self) -> Vec<A11yActionRequest> {
        self.bridge.drain_actions()
    }
}

fn window_bounds(update: &AccessTreeUpdate) -> Option<AkRect> {
    let root = update
        .nodes
        .iter()
        .find(|item| item.semantic.node == update.root)
        .unwrap_or_else(|| {
            panic!(
                "invariant: the accessibility update holds its root {:?}",
                update.root
            )
        });
    let bounds = root.bounds?;
    Some(AkRect::new(
        0.0,
        0.0,
        f64::from(bounds.right()),
        f64::from(bounds.bottom()),
    ))
}
