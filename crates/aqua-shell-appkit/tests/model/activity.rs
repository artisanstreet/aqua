use aqua_protocol::Instant;
use aqua_shell_appkit::model::activity::{Activity, Step, QUIET};
use std::time::Duration;

const FRAME: Duration = Duration::from_millis(16);

#[test]
fn occasional_turns_let_the_app_nap() {
    let start = Instant::default();
    let (state, _) = Activity::default().turned(start);
    assert_eq!(state.turned(start + QUIET).1, Step::Keep);
}

#[test]
fn an_animation_opts_out_until_it_has_been_quiet() {
    let start = Instant::default();
    let (state, _) = Activity::default().turned(start);
    let (state, step) = state.turned(start + FRAME);
    assert_eq!(step, Step::Begin);
    let (state, _) = state.turned(start + FRAME * 2);
    let (state, step) = state.checked(start + FRAME + QUIET);
    assert_eq!(step, Step::CheckIn(FRAME));
    let (state, step) = state.checked(start + FRAME * 2 + QUIET);
    assert_eq!(step, Step::End);
    assert_eq!(state.checked(start + QUIET * 3).1, Step::Keep);
}
