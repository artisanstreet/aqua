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
    let top = canvas.top.max(0.0);
    let right = canvas.right.min(width);
    let bottom = canvas.bottom.min(height);
    let left = canvas.left.max(0.0);
    if right <= left || bottom <= top {
        return ViewInsets::NONE;
    }
    let covered = bottom - visible_bottom.max(top);
    let keyboard = match typing {
        Typing::Active if zoom <= UNZOOMED => covered.max(0.0),
        Typing::Active | Typing::Inactive => 0.0,
    };
    ViewInsets {
        top: (safe_area.top.min(bottom) - top).max(0.0),
        right: (right - (width - safe_area.right).max(left)).max(0.0),
        bottom: (bottom - (height - safe_area.bottom).max(top)).max(0.0),
        left: (safe_area.left.min(right) - left).max(0.0),
        keyboard,
    }
}

pub(crate) fn css_pixels(length: &str) -> Option<f64> {
    match length.strip_suffix("px")?.parse::<f64>() {
        Ok(pixels) if pixels.is_finite() => Some(pixels),
        Ok(_) | Err(_) => None,
    }
}
