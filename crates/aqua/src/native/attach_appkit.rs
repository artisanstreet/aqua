use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use crate::render::link::InitFactory;
use aqua_a11y_ax::{AxAdapter, WakeFn};
use aqua_core::Oklch;
use aqua_graph::Extent;
use aqua_ime_appkit::AppKitIme;
use aqua_protocol::{AquaWindowId, ObservedWindowState, WindowOptions};
use aqua_shell::{AppId, ShellError};

use super::gpu;
use super::inspector::HostInspector;
use super::looping::Host;
use super::platform::shell::{prefs, Window};
use super::window_appkit::{AppKitWindow, AxSink};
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
        Rc::new(AppKitWindow { window })
    }

    pub(super) fn popup_render(
        &self,
        popup: Window,
    ) -> Result<(InitFactory, Duration), ShellError> {
        popup.show()?;
        let lease = popup.layer_lease().ok_or_else(|| {
            ShellError::AppKit(
                "layer_lease",
                format!("popup {} was destroyed", popup.id().raw()),
            )
        })?;
        let factory = gpu::factory(
            popup.id(),
            lease,
            physical(popup),
            self.aqua.fonts().clone(),
            self.aqua.runs().clone(),
            Oklch::TRANSPARENT,
        );
        Ok((factory, popup.refresh_interval().unwrap_or(Duration::ZERO)))
    }

    pub(super) fn attach(
        &mut self,
        id: AquaWindowId,
        window: Window,
        observed: &ObservedWindowState,
        options: &WindowOptions,
    ) {
        prefs::follow_changes(window.waker());
        let inbox = self.aqua.inbox();
        let wake: WakeFn = Arc::new(move || {
            inbox.post(AquaUserEvent::A11yActions(id));
        });
        super::startup_mark("ax_begin");
        let adapter = AxAdapter::attach(window, wake);
        super::startup_mark("ax_done");
        let now = self.aqua.clock();
        if let Some(deadline) = self.app.prepare_accessibility(observed, now) {
            self.aqua.scheduler.request_animation_deadline(id, deadline);
        }
        self.aqua.attach_access(
            id,
            Box::new(AxSink {
                adapter,
                window,
                inspector: self.inspector.as_ref().map(HostInspector::handle),
            }),
        );
        self.aqua.attach_ime(id, Box::new(AppKitIme::new(window)));
        super::startup_mark("window_shown");
        if let Err(error) = window.show() {
            eprintln!("aqua: window {} did not show: {error}", id.raw());
            return;
        }
        super::startup_mark("window_visible");
        let Some(lease) = window.layer_lease() else {
            eprintln!("aqua: window {} has no layer to render into", id.raw());
            return;
        };
        let clear = match options.transparent {
            true => Oklch::TRANSPARENT,
            false => self.aqua.config().backdrop_color.unwrap_or(Oklch::BLACK),
        };
        let factory = gpu::factory(
            id,
            lease,
            physical(window),
            self.aqua.fonts().clone(),
            self.aqua.runs().clone(),
            clear,
        );
        super::startup_mark("factory_built");
        let interval = window.refresh_interval().unwrap_or(Duration::ZERO);
        self.aqua.attach_render(id, factory, interval);
        super::startup_mark("render_attached");
    }
}
