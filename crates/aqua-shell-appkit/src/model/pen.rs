use aqua_core::{PointerDetail, PointerKind, Pressure, TangentialPressure, Tilt, Twist};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tool {
    #[default]
    Pen,
    Puck,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TabletPoint {
    pub pressure: f32,
    pub tangential_pressure: f32,
    pub tilt: (f64, f64),
    pub rotation_degrees: f32,
}

pub fn describe(tool: Tool, point: Option<TabletPoint>) -> (PointerKind, PointerDetail) {
    match (tool, point) {
        (Tool::Pen, Some(point)) => (
            PointerKind::Pen,
            PointerDetail {
                pressure: Pressure::new(point.pressure).into(),
                tangential_pressure: TangentialPressure::new(point.tangential_pressure).into(),
                tilt: Tilt::new((point.tilt.0 * 90.0) as f32, (-point.tilt.1 * 90.0) as f32).into(),
                twist: Twist::new(point.rotation_degrees).into(),
                ..PointerDetail::NOT_REPORTED
            },
        ),
        (Tool::Puck, _) | (Tool::Pen, None) => (PointerKind::Mouse, PointerDetail::NOT_REPORTED),
    }
}
