use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use aqua_shell_uikit::model::pen::{pressure, tilt};

fn leaning(altitude: f64, azimuth: f64) -> (f32, f32) {
    let tilt = tilt(altitude, azimuth).expect("finite angles tilt");
    (tilt.x_degrees().round(), tilt.y_degrees().round())
}

#[test]
fn a_pencil_leans_towards_the_side_its_cap_points_to() {
    assert_eq!(leaning(FRAC_PI_4, 0.0), (45.0, 0.0));
    assert_eq!(leaning(FRAC_PI_4, FRAC_PI_2), (0.0, 45.0));
    assert_eq!(leaning(FRAC_PI_4, PI), (-45.0, 0.0));
}

#[test]
fn an_upright_pencil_has_no_tilt_and_a_flat_one_tilts_fully() {
    assert_eq!(leaning(FRAC_PI_2, 1.0), (0.0, 0.0));
    assert_eq!(leaning(0.0, 0.0), (90.0, 0.0));
}

#[test]
fn a_touch_without_a_force_sensor_reports_no_pressure() {
    assert_eq!(pressure(0.0, 0.0), None);
    assert_eq!(
        pressure(1.0, 4.0).map(|pressure| pressure.get()),
        Some(0.25)
    );
}
