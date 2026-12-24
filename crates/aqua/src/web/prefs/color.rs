use aqua_core::Srgba8;

fn channel(text: &str) -> Option<u8> {
    let Ok(value) = text.trim().parse::<f64>() else {
        return None;
    };
    value
        .is_finite()
        .then(|| value.round().clamp(0.0, 255.0) as u8)
}

fn opacity(text: Option<&str>) -> Option<u8> {
    match text {
        None => Some(255),
        Some(text) => {
            let Ok(value) = text.trim().parse::<f64>() else {
                return None;
            };
            value
                .is_finite()
                .then(|| (value.clamp(0.0, 1.0) * 255.0).round() as u8)
        }
    }
}

pub(super) fn computed_color(keyword: &str, declared: &str, css_value: &str) -> Option<Srgba8> {
    if !keyword.eq_ignore_ascii_case(declared.trim()) {
        return None;
    }
    let trimmed = css_value.trim();
    let inner = trimmed
        .strip_prefix("rgba(")
        .or_else(|| trimmed.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let mut parts = inner.split(',');
    let red = channel(parts.next()?)?;
    let green = channel(parts.next()?)?;
    let blue = channel(parts.next()?)?;
    let alpha = opacity(parts.next())?;
    parts
        .next()
        .is_none()
        .then_some(Srgba8::new(red, green, blue, alpha))
}
