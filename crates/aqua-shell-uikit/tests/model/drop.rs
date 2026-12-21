use aqua_core::Point;
use aqua_shell_uikit::model::drop::{Gathering, Offered};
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
    let text = Offered {
        named: false,
        media: false,
        link: false,
    };
    assert!(!text.is_file());
    assert!(!Offered {
        named: true,
        link: true,
        ..text
    }
    .is_file());
    assert!(Offered {
        media: true,
        ..text
    }
    .is_file());
}
