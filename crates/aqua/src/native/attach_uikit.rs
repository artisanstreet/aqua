use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use aqua_a11y_uikit::{UiAccessAdapter, WakeFn};
use aqua_core::Oklch;
use aqua_graph::Extent;
use aqua_ime_uikit::UiKitIme;
use aqua_protocol::{AquaWindowId, ObservedWindowState, WindowOptions};
use aqua_shell::AppId;

use super::gpu;
use super::inspector::HostInspector;
use super::looping::Host;
use super::platform::shell::{prefs, Window};
use super::window_uikit::{AccessAdapterSink, UiKitWindow};
use crate::inbox::AquaUserEvent;
use crate::native_window::NativeWindow;
use crate::runtime::Application;

pub(super) struct Desktop;

impl Desktop {
    pub(super) fn new(_app_id: Option<AppId>) -> Desktop {
        Desktop
    }

    pub(super) fn preferences_changed(&mut self) -> bool {
        prefs::take_changed()
    }
}

fn physical(window: Window) -> Extent {
    let (width, height) = window.inner_size();
    Extent {
        width: width.max(1),
        height: height.max(1),
    }
}

impl<A: Application + 'static> Host<A> {
    pub(super) fn native_window(&self, window: Window) -> Rc<dyn NativeWindow> {
        Rc::new(UiKitWindow { window })
    }

    pub(super) fn attach(
        &mut self,
        id: AquaWindowId,
        window: Window,
        observed: &ObservedWindowState,
        _options: &WindowOptions,
    ) {
        prefs::follow_changes(window.waker());
        let inbox = self.aqua.inbox();
        let wake: WakeFn = Arc::new(move || {
            inbox.post(AquaUserEvent::A11yActions(id));
        });
        let adapter = UiAccessAdapter::attach(window, wake);
        let now = self.aqua.clock();
        if let Some(deadline) = self.app.prepare_accessibility(observed, now) {
            self.aqua.scheduler.request_animation_deadline(id, deadline);
        }
        self.aqua.attach_access(
            id,
            Box::new(AccessAdapterSink {
                adapter,
                inspector: self.inspector.as_ref().map(HostInspector::handle),
            }),
        );
        self.aqua.attach_ime(id, Box::new(UiKitIme::new(window)));
        if let Err(error) = window.show() {
            eprintln!("aqua: window {} did not show: {error}", id.raw());
            return;
        }
        let Some(lease) = window.layer_lease() else {
            eprintln!("aqua: window {} has no layer to render into", id.raw());
            return;
        };
        let clear = self.aqua.config().backdrop_color.unwrap_or(Oklch::BLACK);
        let factory = gpu::factory(
            id,
            lease,
            physical(window),
            self.aqua.fonts().clone(),
            self.aqua.runs().clone(),
            clear,
        );
        let interval = window.refresh_interval().unwrap_or(Duration::ZERO);
        self.aqua.attach_render(id, factory, interval);
        super::startup_mark("render_attached");
    }
}
