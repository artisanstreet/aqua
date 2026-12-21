use aqua_core::Point;
use aqua_shell_uikit::model::drop::{file_index, Gathering, Representation::*};
use aqua_shell_uikit::FileDrag;

const AT: Point = Point { x: 4.0, y: 8.0 };

#[test]
fn a_drop_reports_once_every_file_is_in_and_keeps_their_order() {
    let mut gathering = Gathering::new(AT, 2);
    assert_eq!(gathering.arrived(1, Some("second.txt".into())), None);
    assert_eq!(
        gathering.arrived(0, Some("first.txt".into())),
        Some(FileDrag::Drop {
            paths: vec!["first.txt".into(), "second.txt".into()],
            position: AT,
        })
    );
}

#[test]
fn a_file_that_fails_to_load_does_not_take_the_others_with_it() {
    let mut gathering = Gathering::new(AT, 2);
    assert_eq!(gathering.arrived(0, None), None);
    assert_eq!(
        gathering.arrived(1, Some("kept.txt".into())),
        Some(FileDrag::Drop {
            paths: vec!["kept.txt".into()],
            position: AT,
        })
    );
}

#[test]
fn a_drop_that_delivers_nothing_ends_the_drag() {
    assert_eq!(
        Gathering::new(AT, 1).arrived(0, None),
        Some(FileDrag::Leave)
    );
}

#[test]
fn dragged_text_and_links_are_not_files() {
    assert_eq!(file_index(&[Data], false), None);
    assert_eq!(file_index(&[Link, Data], true), None);
    assert_eq!(file_index(&[Media], false), Some(0));
    assert_eq!(file_index(&[Folder], false), Some(0));
}

#[test]
fn an_unnamed_file_is_loaded_from_its_contents_before_its_url() {
    assert_eq!(file_index(&[FileUrl, Data, Link], false), Some(1));
    assert_eq!(file_index(&[FileUrl, Media], false), Some(1));
    assert_eq!(file_index(&[FileUrl], false), Some(0));
    assert_eq!(file_index(&[Link], true), None);
    assert_eq!(file_index(&[], true), None);
}
