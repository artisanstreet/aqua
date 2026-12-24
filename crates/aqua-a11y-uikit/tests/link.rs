use aqua_a11y_uikit::{LinkChange, LinkEvent, TextLink};

type Link = TextLink<u8, u32>;

const FIELD: u8 = 1;
const OTHER_FIELD: u8 = 2;

fn run(events: &[LinkEvent<u8, u32>]) -> (Link, Vec<LinkChange<u8, u32>>) {
    events
        .iter()
        .fold((Link::Idle, Vec::new()), |(link, mut changes), event| {
            let (next, change) = link.step(*event);
            changes.push(change);
            (next, changes)
        })
}

#[test]
fn editing_links_the_view_once_focus_reaches_the_field() {
    let (link, changes) = run(&[
        LinkEvent::Began(FIELD, None),
        LinkEvent::Focused(None),
        LinkEvent::Focused(Some(7)),
        LinkEvent::Focused(Some(7)),
    ]);
    assert_eq!(link, TextLink::Linked(FIELD, 7));
    assert_eq!(
        changes,
        [
            LinkChange::Keep,
            LinkChange::Keep,
            LinkChange::Link(FIELD, 7),
            LinkChange::Keep,
        ]
    );
}

#[test]
fn focus_moving_to_another_field_relinks_and_leaving_text_unlinks() {
    let (link, changes) = run(&[
        LinkEvent::Began(FIELD, Some(7)),
        LinkEvent::Focused(Some(9)),
        LinkEvent::Focused(None),
        LinkEvent::Focused(Some(9)),
    ]);
    assert_eq!(link, TextLink::Linked(FIELD, 9));
    assert_eq!(
        changes,
        [
            LinkChange::Link(FIELD, 7),
            LinkChange::Link(FIELD, 9),
            LinkChange::Unlink,
            LinkChange::Link(FIELD, 9),
        ]
    );
}

#[test]
fn ending_an_edit_unlinks_and_focus_alone_never_links() {
    let (link, changes) = run(&[
        LinkEvent::Began(FIELD, Some(7)),
        LinkEvent::Ended,
        LinkEvent::Focused(Some(7)),
        LinkEvent::Ended,
    ]);
    assert_eq!(link, TextLink::Idle);
    assert_eq!(
        changes,
        [
            LinkChange::Link(FIELD, 7),
            LinkChange::Unlink,
            LinkChange::Keep,
            LinkChange::Keep,
        ]
    );
}

#[test]
fn a_new_editing_view_takes_over_the_link() {
    let (link, changes) = run(&[
        LinkEvent::Began(FIELD, Some(7)),
        LinkEvent::Began(OTHER_FIELD, Some(7)),
        LinkEvent::Began(OTHER_FIELD, None),
    ]);
    assert_eq!(link, TextLink::Editing(OTHER_FIELD));
    assert_eq!(
        changes,
        [
            LinkChange::Link(FIELD, 7),
            LinkChange::Link(OTHER_FIELD, 7),
            LinkChange::Unlink,
        ]
    );
}
