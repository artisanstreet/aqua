use aqua_core::CursorIcon;
use aqua_shell_uikit::model::cursor::{double_arrow, shape, PointerShape};

fn tip(icon: CursorIcon) -> (bool, bool) {
    let PointerShape::Arrows { clockwise_degrees } = shape(icon) else {
        panic!("{icon:?} points along an axis");
    };
    let (x, y) = double_arrow(clockwise_degrees)[0];
    (x > 1.0, y > 1.0)
}

#[test]
fn diagonal_resize_pointers_follow_the_corner_they_resize() {
    assert_eq!(tip(CursorIcon::NwseResize), (true, true));
    let PointerShape::Arrows { clockwise_degrees } = shape(CursorIcon::NeswResize) else {
        panic!("a corner resize points along an axis");
    };
    let (x, y) = double_arrow(clockwise_degrees)[0];
    assert!(x * y < 0.0, "{x}, {y} should join the other two corners");
}

#[test]
fn edge_resize_pointers_follow_the_direction_the_edge_moves() {
    assert_eq!(tip(CursorIcon::ColResize), (true, false));
    assert_eq!(tip(CursorIcon::RowResize), (false, true));
}
