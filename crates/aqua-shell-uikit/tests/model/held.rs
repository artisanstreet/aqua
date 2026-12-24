use aqua_core::Modifiers;
use aqua_shell_uikit::model::held::HeldModifiers;

const LEFT_SHIFT: isize = 0xE1;
const RIGHT_SHIFT: isize = 0xE5;
const LEFT_COMMAND: isize = 0xE3;
const LEFT_OPTION: isize = 0xE2;

#[test]
fn releasing_one_modifier_keeps_the_others_held() {
    let held = HeldModifiers::NONE
        .pressed(LEFT_COMMAND)
        .pressed(LEFT_SHIFT)
        .released(LEFT_SHIFT);
    assert_eq!(held.modifiers(), Modifiers::LOGO);
}

#[test]
fn shift_stays_held_until_both_shift_keys_are_released() {
    let both = HeldModifiers::NONE.pressed(LEFT_SHIFT).pressed(RIGHT_SHIFT);
    assert_eq!(both.released(LEFT_SHIFT).modifiers(), Modifiers::SHIFT);
    assert_eq!(
        both.released(LEFT_SHIFT).released(RIGHT_SHIFT).modifiers(),
        Modifiers::NONE
    );
}

#[test]
fn a_key_press_corrects_modifiers_pressed_or_released_while_the_app_was_not_listening() {
    let stale = HeldModifiers::NONE.pressed(LEFT_OPTION);
    let reported = Modifiers::LOGO.union(Modifiers::SHIFT);
    let corrected = stale.reconciled(reported);
    assert_eq!(corrected.modifiers(), reported);
    assert_eq!(
        corrected
            .released(LEFT_COMMAND)
            .released(LEFT_SHIFT)
            .modifiers(),
        Modifiers::NONE
    );
}

#[test]
fn reconciling_keeps_the_side_that_is_actually_held() {
    let right = HeldModifiers::NONE.pressed(RIGHT_SHIFT);
    let corrected = right.reconciled(Modifiers::SHIFT);
    assert_eq!(corrected, right);
    assert_eq!(corrected.released(RIGHT_SHIFT).modifiers(), Modifiers::NONE);
}

#[test]
fn letters_are_not_modifiers() {
    assert_eq!(HeldModifiers::NONE.pressed(0x04), HeldModifiers::NONE);
}
