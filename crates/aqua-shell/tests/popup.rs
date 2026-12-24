use aqua_core::Rect;
use aqua_shell::PopupPlacement;

#[test]
fn a_popup_uses_its_two_scaled_edges_on_a_monitor_left_of_the_primary_screen() {
    let placement = PopupPlacement {
        frame: Rect::from_edges(3.0, -3.0, 6.0, 204.0),
    };
    assert_eq!(placement.physical((-1200, 140), 1.5), (-1195, 135, 4, 311));
}
