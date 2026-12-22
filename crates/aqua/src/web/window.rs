use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use aqua_core::Rect;
use aqua_core::{ClickSettings, CursorIcon, KeyboardCapture};
use aqua_protocol::chrome::DragRegions;
use aqua_protocol::monitor::DisplayInfo;
use aqua_protocol::window::WindowError;
use aqua_protocol::{BadgeError, LogicalSize, TaskbarBadge};
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{HtmlCanvasElement, HtmlElement, Window};

use super::Viewport;
use crate::native_window::NativeWindow;

pub(super) struct Surface {
    pub(super) viewport: Cell<Viewport>,
    pub(super) refresh: Cell<Option<Duration>>,
    pub(super) keyboard: Cell<KeyboardCapture>,
}

impl Surface {
    pub(super) fn new(viewport: Viewport, refresh: Option<Duration>) -> Self {
        Self {
            viewport: Cell::new(viewport),
            refresh: Cell::new(refresh),
            keyboard: Cell::new(KeyboardCapture::Released),
        }
    }
}

fn lock_system_keys(browser: &Window, capture: KeyboardCapture) -> Result<(), JsValue> {
    let keyboard = js_sys::Reflect::get(&browser.navigator(), &JsValue::from_str("keyboard"))?;
    if keyboard.is_undefined() {
        return Ok(());
    }
    let method = match capture {
        KeyboardCapture::Held => "lock",
        KeyboardCapture::Released => "unlock",
    };
    let answer = js_sys::Reflect::get(&keyboard, &JsValue::from_str(method))?
        .dyn_into::<js_sys::Function>()?
        .call0(&keyboard)?;
    if let Ok(locked) = answer.dyn_into::<js_sys::Promise>() {
        wasm_bindgen_futures::spawn_local(async move {
            if let Err(error) = wasm_bindgen_futures::JsFuture::from(locked).await {
                web_sys::console::warn_1(&error);
            }
        });
    }
    Ok(())
}

pub(super) struct BrowserWindow {
    browser: Window,
    canvas: HtmlCanvasElement,
    tab: RefCell<TabTitle>,
    surface: Rc<Surface>,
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
    pub(super) fn new(
        browser: Window,
        canvas: HtmlCanvasElement,
        title: String,
        surface: Rc<Surface>,
    ) -> Self {
        let window = Self {
            browser,
            canvas,
            tab: RefCell::new(TabTitle { title, unread: 0 }),
            surface,
        };
        window.publish_title();
        window
    }

    fn describe_display(&self) -> Result<DisplayInfo, wasm_bindgen::JsValue> {
        let screen = self.browser.screen()?;
        let ratio = self.browser.device_pixel_ratio();
        let physical = |x: i32, y: i32, width: i32, height: i32| Rect {
            x: (f64::from(x) * ratio) as f32,
            y: (f64::from(y) * ratio) as f32,
            w: (f64::from(width) * ratio) as f32,
            h: (f64::from(height) * ratio) as f32,
        };
        Ok(DisplayInfo {
            name: None,
            physical_bounds: physical(0, 0, screen.width()?, screen.height()?),
            physical_work_area: physical(
                screen.avail_left()?,
                screen.avail_top()?,
                screen.avail_width()?,
                screen.avail_height()?,
            ),
            scale_factor: ratio,
            refresh: self.surface.refresh.get(),
        })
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
        self.surface.viewport.get().scale
    }

    fn inner_size(&self) -> (u32, u32) {
        let physical = self.surface.viewport.get().physical;
        (physical.width, physical.height)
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

    fn set_fullscreen(&self, fullscreen: bool) -> Result<(), WindowError> {
        let document = self
            .browser
            .document()
            .ok_or(WindowError::Unsupported("fullscreen"))?;
        let element = document
            .document_element()
            .ok_or(WindowError::Unsupported("fullscreen"))?;
        match (fullscreen, document.fullscreen_element()) {
            (true, None) if !document.fullscreen_enabled() => {
                Err(WindowError::Unsupported("fullscreen"))
            }
            (true, None) => element
                .request_fullscreen()
                .map_err(|error| WindowError::Native(format!("{error:?}"))),
            (false, Some(_)) => {
                document.exit_fullscreen();
                Ok(())
            }
            (true, Some(_)) | (false, None) => Ok(()),
        }
    }

    fn capture_keyboard(&self, capture: KeyboardCapture) {
        if self.surface.keyboard.replace(capture) != capture
            && let Err(error) = lock_system_keys(&self.browser, capture)
        {
            web_sys::console::warn_1(&error);
        }
    }

    fn set_drag_regions(&self, _regions: &DragRegions) {}

    fn click_settings(&self) -> ClickSettings {
        ClickSettings::default()
    }

    fn display(&self) -> Option<DisplayInfo> {
        match self.describe_display() {
            Ok(display) => Some(display),
            Err(error) => {
                web_sys::console::warn_1(&error);
                None
            }
        }
    }

    fn set_badge(&self, badge: Option<TaskbarBadge>) -> Result<(), BadgeError> {
        self.tab.borrow_mut().unread = badge.map_or(0, |badge| badge.count);
        self.publish_title();
        Ok(())
    }

    fn destroy(&self) {}
}
