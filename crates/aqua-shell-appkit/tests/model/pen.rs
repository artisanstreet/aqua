use aqua_core::{PointerDetail, PointerKind};
use aqua_shell_appkit::model::pen::{describe, TabletPoint, Tool};

#[test]
fn a_tablet_puck_is_a_mouse_and_a_stylus_is_a_pen() {
    let point = TabletPoint {
        pressure: 0.4,
        tangential_pressure: 0.0,
        tilt: (0.0, 0.0),
        rotation_degrees: 0.0,
    };
    assert_eq!(
        describe(Tool::Puck, Some(point)),
        (PointerKind::Mouse, PointerDetail::NOT_REPORTED)
    );
    assert_eq!(describe(Tool::Pen, Some(point)).0, PointerKind::Pen);
}
