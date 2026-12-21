use aqua_core::Phase;
use aqua_shell_appkit::model::gesture::NativePhase;

#[test]
fn an_ending_phase_wins_when_appkit_combines_flags() {
    assert_eq!(
        NativePhase::from_bits(0b1100),
        NativePhase::Active(Phase::Ended)
    );
    assert_eq!(
        NativePhase::from_bits(0b10100),
        NativePhase::Active(Phase::Cancelled)
    );
}

#[test]
fn resting_fingers_do_not_start_a_gesture() {
    assert_eq!(NativePhase::from_bits(1 << 5), NativePhase::Resting);
}
