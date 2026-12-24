use aqua_protocol::prefs::TextScale;

const INITIAL_FONT_PX: f64 = 16.0;

pub fn from_root_font(css: &str) -> TextScale {
    css.trim()
        .strip_suffix("px")
        .and_then(|px| px.trim().parse::<f64>().ok())
        .filter(|px| px.is_finite() && *px > 0.0)
        .map_or(TextScale::NORMAL, |px| {
            TextScale::from_percent((px / INITIAL_FONT_PX * 100.0).round() as u32)
        })
}
