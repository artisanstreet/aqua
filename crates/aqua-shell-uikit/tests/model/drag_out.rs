use aqua_core::{Point, Rect};
use aqua_shell_uikit::model::drag_out::{prepare, Content, DragError};

#[test]
fn dragging_only_lifts_the_visible_part_under_the_finger() {
    let text = Content::Text("Drag me".into());
    let viewport = Rect::from_edges(0.0, 0.0, 240.0, 180.0);
    let row = Rect::from_edges(-10.0, -20.0, 250.0, 20.0);
    assert_eq!(
        prepare(&text, Point::new(10.0, 10.0), row, viewport).expect("visible row"),
        Rect::from_edges(0.0, 0.0, 240.0, 20.0)
    );
    for point in [Point::new(-5.0, 0.0), Point::new(10.0, 20.0)] {
        assert!(matches!(
            prepare(&text, point, row, viewport),
            Err(DragError::Outside)
        ));
    }
}

#[test]
fn a_missing_or_relative_file_rejects_the_whole_drag() {
    let bounds = Rect::from_edges(0.0, 0.0, 100.0, 100.0);
    let executable = std::env::current_exe().expect("running test");
    let missing = executable.join("no-such-file");
    let check = |path| {
        prepare(
            &Content::Files(vec![executable.clone(), path]),
            bounds.center(),
            bounds,
            bounds,
        )
    };
    assert!(matches!(check(missing.clone()), Err(DragError::File {path, ..}) if path == missing));
    assert!(matches!(
        check("relative".into()),
        Err(DragError::InvalidPath(_))
    ));
}
