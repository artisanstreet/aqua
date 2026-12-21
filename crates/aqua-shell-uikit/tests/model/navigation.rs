use aqua_shell_uikit::model::navigation::{Direction, Directions, Navigation};
use Direction::{LeftToRight, RightToLeft};

#[test]
fn character_offsets_inside_a_range_count_composed_characters() {
    let navigation = Navigation::new("a👩‍🎨e\u{301}b", &Directions::default());
    assert_eq!(navigation.position(1..8, 1), Some(6));
    assert_eq!(navigation.position(1..8, 2), Some(8));
    assert_eq!(navigation.position(1..8, 3), None);
    assert_eq!(navigation.offset(1..8, 6), Some(1));
    assert_eq!(navigation.offset(1..8, 2), None);
    assert_eq!(navigation.offset(1..8, 0), None);
    assert_eq!(navigation.character(2), Some(1..6));
    assert_eq!(navigation.character(8), Some(8..9));
    assert_eq!(navigation.character(9), Some(8..9));
    assert_eq!(
        Navigation::new("", &Directions::default()).character(0),
        None
    );
}

#[test]
fn layout_movement_follows_rtl_text_and_nested_digit_runs() {
    let rtl = Navigation::new("הָלו", &Directions::default());
    assert_eq!(rtl.step(0, -1), Some(2));
    assert_eq!(rtl.step(2, 1), Some(0));
    assert_eq!(rtl.step(0, 1), None);
    assert_eq!(rtl.visual_edge(0..4, false), Some(4));
    assert_eq!(rtl.visual_edge(0..4, true), Some(0));
    let mixed = Navigation::new("אב 123 ג", &Directions::default());
    assert_eq!(mixed.step(4, 1), Some(5));
    assert_eq!(mixed.step(5, -1), Some(4));
    assert_eq!(mixed.step(0, isize::MIN), None);
    assert_eq!(mixed.visual_edge(3..6, false), Some(3));
    assert_eq!(mixed.visual_edge(3..6, true), Some(6));
    assert_eq!(mixed.adjacent(6, true), Some(3..4));
    assert_eq!(mixed.adjacent(4, true), Some(4..5));
    assert_eq!(mixed.adjacent(5, false), Some(4..5));
    assert_eq!(mixed.step(6, 1), Some(4));
    assert_eq!(mixed.adjacent(0, false), Some(0..1));
}

#[test]
fn writing_direction_resolves_independently_on_each_side_of_a_paragraph_break() {
    let text = "abc\r\nمرحبا\n";
    let mut overrides = Directions::default();
    let navigation = Navigation::new(text, &overrides);
    assert_eq!(navigation.direction(5, true), LeftToRight);
    assert_eq!(navigation.direction(5, false), RightToLeft);
    assert_eq!(navigation.step(3, 1), Some(5));
    assert_eq!(navigation.step(5, 1), Some(3));
    assert_eq!(navigation.step(10, -1), Some(11));
    navigation.set_direction(&mut overrides, 0..5, Some(RightToLeft));
    let changed = Navigation::new(text, &overrides);
    assert_eq!(changed.direction(1, false), RightToLeft);
    assert_eq!(changed.direction(11, false), LeftToRight);
    changed.set_direction(&mut overrides, 3..3, None);
    let reset = Navigation::new(text, &overrides);
    assert_eq!(reset.direction(1, false), LeftToRight);
}
