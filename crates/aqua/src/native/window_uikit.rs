use std::sync::Mutex;

use aqua_a11y_uikit::{Connection, UiAccessAdapter};
use aqua_core::{ClickSettings, CursorIcon, Rect};
use aqua_protocol::chrome::DragRegions;
use aqua_protocol::monitor::DisplayInfo;
use aqua_protocol::window::WindowError;
use aqua_protocol::{A11yActionRequest, AccessTreeUpdate, BadgeError, TaskbarBadge, WindowRequest};
use aqua_shell_uikit::{Unsupported, Window};
use aqua_transport::Inspector;

use crate::native_window::NativeWindow;
use crate::runtime::AccessSink;

type BadgeFailure = (aqua_protocol::WindowId, Option<TaskbarBadge>, BadgeError);

static BADGE_FAILURES: Mutex<Vec<BadgeFailure>> = Mutex::new(Vec::new());

pub(super) fn badge_failures() -> impl Iterator<Item = (WindowRequest, WindowError)> {
    let failures = std::mem::take(
        &mut *BADGE_FAILURES
            .lock()
            .expect("invariant: the iOS badge queue is healthy"),
    );
    failures.into_iter().map(|(id, badge, error)| {
        let error = match error {
            BadgeError::Unsupported => WindowError::Unsupported("taskbar badges"),
            BadgeError::Native(message) => WindowError::Native(message),
        };
        (WindowRequest::SetBadge(id, badge), error)
    })
}

pub struct UiKitWindow {
    pub window: Window,
}

fn rect_of((left, top, right, bottom): (i32, i32, i32, i32)) -> Rect {
    Rect {
        x: left as f32,
        y: top as f32,
        w: (right - left) as f32,
        h: (bottom - top) as f32,
    }
}

impl NativeWindow for UiKitWindow {
    fn scale(&self) -> f64 {
        self.window.scale()
    }

    fn inner_size(&self) -> (u32, u32) {
        self.window.inner_size()
    }

    fn set_dark(&self, dark: bool) {
        self.window.set_dark(dark);
    }

    fn set_material(
        &self,
        material: aqua_protocol::WindowMaterial,
    ) -> aqua_protocol::WindowMaterial {
        self.window.set_material(material).active
    }

    fn set_title(&self, title: &str) {
        self.window.set_title(title);
    }

    fn set_logical_size(&self, _width: f64, _height: f64) {}

    fn set_min_logical_size(&self, _size: Option<aqua_protocol::LogicalSize>) {}

    fn set_visible(&self, visible: bool) {
        match visible {
            true => {
                if let Err(error) = self.window.show() {
                    eprintln!("aqua: show: {error}");
                }
            }
            false => self.window.hide(),
        }
    }

    fn set_minimized(&self, _minimized: bool) {}

    fn set_maximized(&self, _maximized: bool) {}

    fn is_maximized(&self) -> bool {
        true
    }

    fn activate(&self) {
        if let Err(error) = self.window.activate() {
            eprintln!("aqua: activate: {error}");
        }
    }

    fn set_outer_position(&self, _x: i32, _y: i32) {}

    fn center(&self) {}

    fn set_cursor(&self, cursor: CursorIcon) {
        self.window.set_cursor(cursor);
    }

    fn capture_keyboard(&self, capture: aqua_core::KeyboardCapture) {
        self.window.capture_keyboard(capture);
    }

    fn set_drag_regions(&self, regions: &DragRegions) {
        self.window.set_drag_regions(regions);
    }

    fn show_edit_menu(&self, at: aqua_core::Point, menu: aqua_core::EditMenu) {
        self.window.show_edit_menu(at, menu);
    }

    fn click_settings(&self) -> ClickSettings {
        self.window.click_settings()
    }

    fn display(&self) -> Option<DisplayInfo> {
        self.window.monitor().map(|monitor| DisplayInfo {
            name: monitor.name,
            physical_bounds: rect_of(monitor.bounds),
            physical_work_area: rect_of(monitor.work_area),
            scale_factor: monitor.scale,
            refresh: monitor.refresh,
        })
    }

    fn set_badge(&self, badge: Option<TaskbarBadge>) -> Result<(), BadgeError> {
        let id = self.window.id();
        let waker = aqua_shell_uikit::Waker::installed();
        aqua_shell_uikit::badge::set_badge_reporting(badge, move |error| {
            BADGE_FAILURES
                .lock()
                .expect("invariant: the iOS badge queue is healthy")
                .push((id, badge, error));
            waker.wake();
        })
    }

    fn destroy(&self) {
        self.window.destroy();
    }

    fn unsupported(&self, request: &WindowRequest) -> Option<&'static str> {
        match request {
            WindowRequest::SetInnerSize(..) => Some(Unsupported::Size.reason()),
            WindowRequest::SetMinimized(..) => Some(Unsupported::Minimize.reason()),
            WindowRequest::SetMaximized(..) => Some(Unsupported::Maximize.reason()),
            WindowRequest::SetOuterPosition(..) | WindowRequest::Center(_) => {
                Some(Unsupported::Position.reason())
            }
            WindowRequest::Activate(_) if !self.window.can_activate() => {
                Some(Unsupported::Activation.reason())
            }
            _ => None,
        }
    }
}

pub struct AccessAdapterSink {
    pub adapter: UiAccessAdapter,
    pub inspector: Option<Inspector>,
}

impl AccessSink for AccessAdapterSink {
    fn needs_snapshot(&self) -> bool {
        self.inspector.is_some() || self.adapter.connection() == Connection::Connected
    }

    fn connection_epoch(&self) -> u64 {
        self.adapter.epoch()
    }

    fn missed_change(&mut self) {
        self.adapter.missed_change();
    }

    fn apply(&mut self, update: &AccessTreeUpdate) {
        if let Some(inspector) = &self.inspector {
            super::inspector::publish_tree(inspector, update);
        }
        self.adapter.apply(update);
    }

    fn drain_actions(&mut self) -> Vec<A11yActionRequest> {
        self.adapter.drain_actions()
    }
}
