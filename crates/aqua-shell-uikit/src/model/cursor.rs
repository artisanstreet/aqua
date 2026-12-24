use aqua_core::CursorIcon;

const REACH: f64 = 13.0;
const HEAD: f64 = 6.0;
const HEAD_HALF_WIDTH: f64 = 6.0;
const SHAFT_HALF_WIDTH: f64 = 1.5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointerShape {
    System,
    Hidden,
    TextBeam,
    Arrows { clockwise_degrees: f64 },
    FourArrows,
    Cross,
    Barred,
}

#[must_use]
pub fn shape(icon: CursorIcon) -> PointerShape {
    let arrows = |clockwise_degrees| PointerShape::Arrows { clockwise_degrees };
    match icon {
        CursorIcon::Hidden => PointerShape::Hidden,
        CursorIcon::Text => PointerShape::TextBeam,
        CursorIcon::EwResize | CursorIcon::ColResize => arrows(0.0),
        CursorIcon::NwseResize => arrows(45.0),
        CursorIcon::NsResize | CursorIcon::RowResize => arrows(90.0),
        CursorIcon::NeswResize => arrows(135.0),
        CursorIcon::Move => PointerShape::FourArrows,
        CursorIcon::Crosshair => PointerShape::Cross,
        CursorIcon::NotAllowed => PointerShape::Barred,
        CursorIcon::Default
        | CursorIcon::Pointer
        | CursorIcon::Grab
        | CursorIcon::Grabbing
        | CursorIcon::Wait
        | CursorIcon::Progress
        | CursorIcon::Help => PointerShape::System,
    }
}

fn turned(points: &[(f64, f64)], clockwise_degrees: f64) -> Vec<(f64, f64)> {
    let (sin, cos) = clockwise_degrees.to_radians().sin_cos();
    points
        .iter()
        .map(|(x, y)| (x * cos - y * sin, x * sin + y * cos))
        .collect()
}

#[must_use]
pub fn double_arrow(clockwise_degrees: f64) -> Vec<(f64, f64)> {
    let neck = REACH - HEAD;
    turned(
        &[
            (REACH, 0.0),
            (neck, HEAD_HALF_WIDTH),
            (neck, SHAFT_HALF_WIDTH),
            (-neck, SHAFT_HALF_WIDTH),
            (-neck, HEAD_HALF_WIDTH),
            (-REACH, 0.0),
            (-neck, -HEAD_HALF_WIDTH),
            (-neck, -SHAFT_HALF_WIDTH),
            (neck, -SHAFT_HALF_WIDTH),
            (neck, -HEAD_HALF_WIDTH),
        ],
        clockwise_degrees,
    )
}

#[must_use]
pub fn bar(clockwise_degrees: f64) -> Vec<(f64, f64)> {
    let end = REACH - SHAFT_HALF_WIDTH;
    turned(
        &[
            (end, -SHAFT_HALF_WIDTH),
            (end, SHAFT_HALF_WIDTH),
            (-end, SHAFT_HALF_WIDTH),
            (-end, -SHAFT_HALF_WIDTH),
        ],
        clockwise_degrees,
    )
}

#[must_use]
pub fn ring() -> (f64, f64) {
    (REACH, REACH - SHAFT_HALF_WIDTH * 2.0)
}
