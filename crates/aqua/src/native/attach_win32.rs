use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use aqua_a11y_uia::{UiaAdapter, WakeFn};
use aqua_core::Oklch;
use aqua_graph::Extent;
use aqua_ime_tsf::TsfIme;
use aqua_protocol::{AquaWindowId, ObservedWindowState, WindowOptions};
use aqua_shell::ShellError;

use super::gpu;
use super::hook::UiaHook;
use super::inspector::HostInspector;
use super::looping::Host;
use super::platform::shell::{self, Window};
use super::window::{UiaSink, Win32Window};
use crate::inbox::AquaUserEvent;
use crate::native_window::NativeWindow;
use crate::render::link::InitFactory;
use crate::runtime::Application;

fn physical(window: Window) -> Extent {
    let (width, height) = window.inner_size();
    Extent {
        width: width.max(1),
        height: height.max(1),
    }
}

fn refresh_interval(window: Window) -> Duration {
    gpu::refresh_of(window.raw_hwnd())
        .map(Duration::from_nanos)
        .unwrap_or(Duration::ZERO)
}

impl<A: Application + 'static> Host<A> {
    pub(super) fn native_window(&self, window: Window) -> Rc<dyn NativeWindow> {
        Rc::new(Win32Window { window })
    }

    pub(super) fn popup_render(
        &self,
        popup: Window,
    ) -> Result<(InitFactory, Duration), ShellError> {
        popup.show();
        let factory = gpu::factory(
            popup.id(),
            popup.raw_hwnd(),
            physical(popup),
            self.aqua.fonts().clone(),
            self.aqua.runs().clone(),
            Oklch::TRANSPARENT,
        );
        Ok((factory, refresh_interval(popup)))
    }

    pub(super) fn attach(
        &mut self,
        id: AquaWindowId,
        window: Window,
        observed: &ObservedWindowState,
        options: &WindowOptions,
    ) {
        let inbox = self.aqua.inbox();
        let wake: WakeFn = Arc::new(move || {
            inbox.post(AquaUserEvent::A11yActions(id));
        });
        super::startup_mark("uia_begin");
        let attached = UiaAdapter::attach_routed(id.raw() as isize, wake);
        super::startup_mark("uia_done");
        match attached {
            Ok((adapter, router)) => {
                shell::add_message_hook(UiaHook::new(id.raw() as isize, router));
                let now = self.aqua.clock();
                if let Some(deadline) = self.app.prepare_accessibility(observed, now) {
                    self.aqua.scheduler.request_animation_deadline(id, deadline);
                }
                self.aqua.attach_access(
                    id,
                    Box::new(UiaSink {
                        adapter,
                        inspector: self.inspector.as_ref().map(HostInspector::handle),
                    }),
                );
            }
            Err(error) => eprintln!("aqua: uia attach failed: {error:?}"),
        }
        super::startup_mark("ime_begin");
        let hwnd = id.raw() as isize;
        let ime = aqua_shell_win32::input::with_dead_keys(hwnd, TsfIme::from_hwnd(hwnd));
        self.aqua.attach_ime(id, Box::new(ime));
        super::startup_mark("window_shown");
        window.show();
        super::startup_mark("window_visible");
        let clear = match options.transparent {
            true => Oklch::TRANSPARENT,
            false => self.aqua.config().backdrop_color.unwrap_or(Oklch::BLACK),
        };
        let factory = gpu::factory(
            id,
            id.raw() as isize,
            physical(window),
            self.aqua.fonts().clone(),
            self.aqua.runs().clone(),
            clear,
        );
        super::startup_mark("factory_built");
        let interval = refresh_interval(window);
        self.aqua.attach_render(id, factory, interval);
        super::startup_mark("render_attached");
    }
}
