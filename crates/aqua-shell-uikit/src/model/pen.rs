use aqua_core::{Pressure, Tilt};

#[must_use]
pub fn pressure(force: f64, maximum: f64) -> Option<Pressure> {
    (maximum > 0.0)
        .then(|| Pressure::new((force / maximum) as f32))
        .flatten()
}

#[must_use]
pub fn tilt(altitude: f64, azimuth: f64) -> Option<Tilt> {
    let lean = |along: f64| (along * altitude.cos()).atan2(altitude.sin()).to_degrees() as f32;
    Tilt::new(lean(azimuth.cos()), lean(azimuth.sin()))
}
