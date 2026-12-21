use aqua_shell_uikit::model::repeat::{KeyRepeat, RepeatChange};

const LEFT_ARROW: isize = 0x50;
const RIGHT_ARROW: isize = 0x4F;

#[test]
fn a_held_key_repeats_until_it_is_released() {
    let mut repeat = KeyRepeat::Idle;
    assert_eq!(repeat.press(LEFT_ARROW, Some("left")), RepeatChange::Start);
    assert_eq!(repeat.action(), Some(&"left"));
    assert_eq!(repeat.release(LEFT_ARROW), RepeatChange::Stop);
    assert_eq!(repeat.action(), None);
}

#[test]
fn the_latest_key_repeats_and_releasing_an_earlier_one_does_not_stop_it() {
    let mut repeat = KeyRepeat::Idle;
    repeat.press(LEFT_ARROW, Some("left"));
    assert_eq!(
        repeat.press(RIGHT_ARROW, Some("right")),
        RepeatChange::Start
    );
    assert_eq!(repeat.release(LEFT_ARROW), RepeatChange::Keep);
    assert_eq!(repeat.action(), Some(&"right"));
}

#[test]
fn pressing_a_key_the_text_system_repeats_stops_the_app_repeat() {
    let mut repeat = KeyRepeat::Idle;
    repeat.press(LEFT_ARROW, Some("left"));
    assert_eq!(repeat.press(0x04, None), RepeatChange::Stop);
    assert_eq!(repeat.press(0x05, None), RepeatChange::Keep);
}

#[test]
fn losing_focus_stops_the_repeat() {
    let mut repeat = KeyRepeat::Idle;
    repeat.press(LEFT_ARROW, Some("left"));
    assert_eq!(repeat.clear(), RepeatChange::Stop);
    assert_eq!(repeat.clear(), RepeatChange::Keep);
}
