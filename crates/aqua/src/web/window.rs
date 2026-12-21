use std::cell::RefCell;

use aqua_core::{ClickSettings, CursorIcon};
use aqua_protocol::chrome::DragRegions;
use aqua_protocol::monitor::DisplayInfo;
use aqua_protocol::{BadgeError, LogicalSize, TaskbarBadge};
use wasm_bindgen::JsCast;
use web_sys::{HtmlCanvasElement, HtmlElement, Window};

use crate::native_window::NativeWindow;

pub(super) struct BrowserWindow {
    browser: Window,
    canvas: HtmlCanvasElement,
    tab: RefCell<TabTitle>,
}

#[derive(Default)]
struct TabTitle {
    title: String,
    unread: u32,
}

impl TabTitle {
    fn text(&self) -> String {
        match self.unread {
            0 => self.title.clone(),
            count => format!("({count}) {}", self.title),
        }
    }
}

impl BrowserWindow {
    pub(super) fn new(browser: Window, canvas: HtmlCanvasElement, title: String) -> Self {
        let window = Self {
            browser,
            canvas,
            tab: RefCell::new(TabTitle { title, unread: 0 }),
        };
        window.publish_title();
        window
    }

    fn publish_title(&self) {
        if let Some(document) = self.browser.document() {
            document.set_title(&self.tab.borrow().text());
        }
    }
}

pub(super) const fn css_cursor(cursor: CursorIcon) -> &'static str {
    match cursor {
        CursorIcon::Default => "default",
        CursorIcon::Text => "text",
        CursorIcon::Pointer => "pointer",
        CursorIcon::Crosshair => "crosshair",
        CursorIcon::Move => "move",
        CursorIcon::NotAllowed => "not-allowed",
        CursorIcon::EwResize => "ew-resize",
        CursorIcon::NsResize => "ns-resize",
        CursorIcon::ColResize => "col-resize",
        CursorIcon::RowResize => "row-resize",
        CursorIcon::Grab => "grab",
        CursorIcon::Grabbing => "grabbing",
        CursorIcon::NeswResize => "nesw-resize",
        CursorIcon::NwseResize => "nwse-resize",
        CursorIcon::Wait => "wait",
        CursorIcon::Progress => "progress",
        CursorIcon::Help => "help",
        CursorIcon::Hidden => "none",
    }
}

impl NativeWindow for BrowserWindow {
    fn scale(&self) -> f64 {
        self.browser.device_pixel_ratio().max(1.0)
    }

    fn inner_size(&self) -> (u32, u32) {
        (self.canvas.width(), self.canvas.height())
    }

    fn set_title(&self, title: &str) {
        title.clone_into(&mut self.tab.borrow_mut().title);
        self.publish_title();
    }

    fn set_logical_size(&self, _width: f64, _height: f64) {}

    fn set_min_logical_size(&self, _size: Option<LogicalSize>) {}

    fn set_visible(&self, _visible: bool) {}

    fn set_minimized(&self, _minimized: bool) {}

    fn set_maximized(&self, _maximized: bool) {}

    fn is_maximized(&self) -> bool {
        false
    }

    fn activate(&self) {
        if let Err(error) = self.canvas.focus() {
            web_sys::console::warn_1(&error);
        }
    }

    fn set_outer_position(&self, _x: i32, _y: i32) {}

    fn center(&self) {}

    fn set_cursor(&self, cursor: CursorIcon) {
        let host = self
            .canvas
            .parent_element()
            .and_then(|parent| parent.dyn_into::<HtmlElement>().ok())
            .unwrap_or_else(|| self.canvas.clone().into());
        let style = host.style();
        let next = css_cursor(cursor);
        if style.get_property_value("cursor").ok().as_deref() != Some(next)
            && let Err(error) = style.set_property("cursor", next)
        {
            web_sys::console::warn_1(&error);
        }
    }

    fn set_drag_regions(&self, _regions: &DragRegions) {}

    fn click_settings(&self) -> ClickSettings {
        ClickSettings::default()
    }

    fn display(&self) -> Option<DisplayInfo> {
        None
    }

    fn set_badge(&self, badge: Option<TaskbarBadge>) -> Result<(), BadgeError> {
        self.tab.borrow_mut().unread = badge.map_or(0, |badge| badge.count);
        self.publish_title();
        Ok(())
    }

    fn destroy(&self) {}
}
