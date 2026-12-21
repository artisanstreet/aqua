use aqua_core::Rect;

use crate::{Chrome, WindowKind, WindowOptions};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PopupPlacement {
    pub frame: Rect,
}

impl PopupPlacement {
    pub fn physical(&self, origin: (i32, i32), scale: f64) -> (i32, i32, i32, i32) {
        let edge = |value: f32| (f64::from(value) * scale).round() as i32;
        let (left, top) = (edge(self.frame.x), edge(self.frame.y));
        (
            origin.0 + left,
            origin.1 + top,
            (edge(self.frame.right()) - left).max(1),
            (edge(self.frame.bottom()) - top).max(1),
        )
    }
}

impl WindowOptions {
    pub fn popup(placement: &PopupPlacement) -> Self {
        Self {
            title: String::new(),
            kind: WindowKind::Popup,
            chrome: Chrome::Native,
            caption_buttons: false,
            logical_size: (f64::from(placement.frame.w), f64::from(placement.frame.h)),
            resizable: false,
            minimizable: false,
            maximizable: false,
            closable: false,
            visible: false,
            alpha_surface: true,
            ..Self::default()
        }
    }
}
