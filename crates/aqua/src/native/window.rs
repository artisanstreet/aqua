use aqua_a11y_uia::{Connection, UiaAdapter};
use aqua_core::{ClickSettings, CursorIcon, Rect};
use aqua_protocol::chrome::DragRegions;
use aqua_protocol::monitor::DisplayInfo;
use aqua_protocol::window::WindowError;
use aqua_protocol::{A11yActionRequest, AccessTreeUpdate, BadgeError, TaskbarBadge};
use aqua_shell_win32::{Activation, Window};
use aqua_transport::Inspector;

use crate::native_window::NativeWindow;
use crate::runtime::AccessSink;

pub struct Win32Window {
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

impl NativeWindow for Win32Window {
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

    fn set_logical_size(&self, width: f64, height: f64) {
        self.window.set_logical_size(width, height);
    }

    fn set_min_logical_size(&self, size: Option<aqua_protocol::LogicalSize>) {
        self.window
            .set_min_logical_size(size.map(|size| (size.width, size.height)));
    }

    fn set_max_logical_size(
        &self,
        size: Option<aqua_protocol::LogicalSize>,
    ) -> Result<(), WindowError> {
        self.window
            .set_max_logical_size(size.map(|size| (size.width, size.height)));
        Ok(())
    }

    fn set_closable(&self, closable: bool) -> Result<(), WindowError> {
        self.window.set_closable(closable);
        Ok(())
    }

    fn set_fullscreen(&self, fullscreen: bool) -> Result<(), WindowError> {
        self.window
            .set_fullscreen(fullscreen)
            .map_err(|error| WindowError::Native(error.to_string()))
    }

    fn set_always_on_top(&self, on_top: bool) -> Result<(), WindowError> {
        self.window
            .set_topmost(on_top)
            .map_err(|error| WindowError::Native(error.to_string()))
    }

    fn set_visible(&self, visible: bool) {
        match visible {
            true => self.window.show(),
            false => self.window.hide(),
        }
    }

    fn set_minimized(&self, minimized: bool) {
        match minimized {
            true => self.window.minimize(),
            false => self.window.restore(),
        }
    }

    fn set_maximized(&self, maximized: bool) {
        if self.window.is_maximized() != maximized {
            self.window.toggle_maximize();
        }
    }

    fn is_maximized(&self) -> bool {
        self.window.is_maximized()
    }

    fn activate(&self) {
        match self.window.activate() {
            Activation::Foreground => {}
            Activation::Refused => eprintln!(
                "aqua: window {:#x} was refused the foreground and flashes its taskbar button instead",
                self.window.raw_hwnd()
            ),
        }
    }

    fn set_outer_position(&self, x: i32, y: i32) {
        self.window.set_position(x, y);
    }

    fn center(&self) {
        let (left, top, right, bottom) = self.window.outer_rect();
        if let Some(monitor) = self.window.monitor() {
            let (wl, wt, wr, wb) = monitor.work_area;
            let x = wl + ((wr - wl) - (right - left)) / 2;
            let y = wt + ((wb - wt) - (bottom - top)) / 2;
            self.window.set_position(x, y);
        }
    }

    fn set_cursor(&self, cursor: CursorIcon) {
        self.window.set_cursor(cursor);
    }

    fn capture_keyboard(&self, capture: aqua_core::KeyboardCapture) {
        self.window.capture_keyboard(capture);
    }

    fn set_drag_regions(&self, regions: &DragRegions) {
        self.window.set_drag_regions(regions);
    }

    fn click_settings(&self) -> ClickSettings {
        self.window.click_settings()
    }

    fn display(&self) -> Option<DisplayInfo> {
        self.window.monitor().map(|monitor| DisplayInfo {
            name: None,
            physical_bounds: rect_of(monitor.bounds),
            physical_work_area: rect_of(monitor.work_area),
            scale_factor: monitor.scale,
            refresh: monitor.refresh,
        })
    }

    fn set_badge(&self, badge: Option<TaskbarBadge>) -> Result<(), BadgeError> {
        aqua_shell_win32::taskbar::set_badge(&self.window.native_handle(), badge)
    }

    fn destroy(&self) {
        self.window.destroy();
    }

    fn attach_composition(&self, content: &dyn std::any::Any) -> bool {
        content
            .downcast_ref::<super::gpu::CompositionContent>()
            .is_some_and(|content| self.window.attach_composition_surface(&content.0).is_ok())
    }
}

pub struct UiaSink {
    pub adapter: UiaAdapter,
    pub inspector: Option<Inspector>,
}

impl AccessSink for UiaSink {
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
        let started = std::time::Instant::now();
        let _span = aqua_protocol::probe::span(aqua_protocol::probe::Phase::Build);
        if let Some(inspector) = &self.inspector {
            super::inspector::publish_tree(inspector, update);
        }
        self.adapter.apply(update);
        crate::profile::note(|| {
            format!(
                "access_apply={}us nodes={}",
                started.elapsed().as_micros(),
                update.nodes.len()
            )
        });
    }

    fn drain_actions(&mut self) -> Vec<A11yActionRequest> {
        self.adapter.drain_actions()
    }
}
