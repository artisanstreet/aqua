use aqua_protocol::ViewInsets;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Edges {
    pub(crate) top: f64,
    pub(crate) right: f64,
    pub(crate) bottom: f64,
    pub(crate) left: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Typing {
    Active,
    Inactive,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Page {
    pub(crate) canvas: Edges,
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) safe_area: Edges,
    pub(crate) visible_bottom: f64,
    pub(crate) zoom: f64,
}

const UNZOOMED: f64 = 1.01;

pub(crate) fn view_insets(page: Page, typing: Typing) -> ViewInsets {
    let Page {
        canvas,
        width,
        height,
        safe_area,
        visible_bottom,
        zoom,
    } = page;
    let covered = canvas.bottom.min(height) - visible_bottom;
    let keyboard = match typing {
        Typing::Active if zoom <= UNZOOMED => covered.max(0.0),
        Typing::Active | Typing::Inactive => 0.0,
    };
    ViewInsets {
        top: (safe_area.top - canvas.top).max(0.0),
        right: (canvas.right - (width - safe_area.right)).max(0.0),
        bottom: (canvas.bottom - (height - safe_area.bottom)).max(0.0),
        left: (safe_area.left - canvas.left).max(0.0),
        keyboard,
    }
}

pub(crate) fn css_pixels(length: &str) -> Option<f64> {
    length
        .strip_suffix("px")
        .and_then(|number| number.parse::<f64>().ok())
        .filter(|number| number.is_finite())
}
