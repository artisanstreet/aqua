use aqua_core::{ClickSettings, CursorIcon};
use aqua_protocol::chrome::DragRegions;
use aqua_protocol::monitor::DisplayInfo;
use aqua_protocol::window::WindowError;
use aqua_protocol::{BadgeError, LogicalSize, TaskbarBadge, WindowRequest};

pub trait NativeWindow {
    fn scale(&self) -> f64;
    fn inner_size(&self) -> (u32, u32);
    fn set_material(&self, _: aqua_protocol::WindowMaterial) -> aqua_protocol::WindowMaterial {
        aqua_protocol::WindowMaterial::Solid
    }
    fn set_dark(&self, _dark: bool) {}
    fn set_title(&self, title: &str);
    fn set_logical_size(&self, width: f64, height: f64);
    fn set_min_logical_size(&self, size: Option<LogicalSize>);
    fn set_max_logical_size(&self, _size: Option<LogicalSize>) -> Result<(), WindowError> {
        Err(WindowError::Unsupported("maximum window size"))
    }
    fn set_closable(&self, _closable: bool) -> Result<(), WindowError> {
        Err(WindowError::Unsupported("disabling the close button"))
    }
    fn set_fullscreen(&self, _fullscreen: bool) -> Result<(), WindowError> {
        Err(WindowError::Unsupported("fullscreen"))
    }
    fn set_always_on_top(&self, _on_top: bool) -> Result<(), WindowError> {
        Err(WindowError::Unsupported("always on top"))
    }
    fn set_visible(&self, visible: bool);
    fn set_minimized(&self, minimized: bool);
    fn set_maximized(&self, maximized: bool);
    fn is_maximized(&self) -> bool;
    fn activate(&self);
    fn set_outer_position(&self, x: i32, y: i32);
    fn center(&self);
    fn set_cursor(&self, cursor: CursorIcon);
    fn capture_keyboard(&self, _capture: aqua_core::KeyboardCapture) {}
    fn set_drag_regions(&self, regions: &DragRegions);
    fn show_edit_menu(&self, _at: aqua_core::Point, _menu: aqua_core::EditMenu) {}
    fn click_settings(&self) -> ClickSettings;
    fn display(&self) -> Option<DisplayInfo>;
    fn set_badge(&self, badge: Option<TaskbarBadge>) -> Result<(), BadgeError>;
    fn destroy(&self);
    fn attach_composition(&self, _content: &dyn std::any::Any) -> bool {
        false
    }
    fn unsupported(&self, _request: &WindowRequest) -> Option<&'static str> {
        None
    }
}
