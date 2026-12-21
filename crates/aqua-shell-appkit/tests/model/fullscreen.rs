use aqua_shell_appkit::model::fullscreen::{Fullscreen, Step, TRIES};

fn toggled(step: Step) -> u64 {
    match step {
        Step::Toggle { generation } => generation,
        other => panic!("expected a toggle, got {other:?}"),
    }
}

#[test]
fn a_request_appkit_ignores_is_sent_again_a_few_times_and_then_reported() {
    let (mut state, step) = Fullscreen::default().request(true, false);
    let mut generation = toggled(step);
    for _ in 1..TRIES {
        let (next, step) = state.expired(generation, false);
        generation = toggled(step);
        state = next;
    }
    let (state, step) = state.expired(generation, false);
    assert_eq!(step, Step::GiveUp { wanted: true });
    assert_eq!(state.expired(generation, false).1, Step::Wait);
}

#[test]
fn a_request_made_during_the_transition_runs_once_it_finishes() {
    let (state, _) = Fullscreen::default().request(true, false);
    let state = state.started(true);
    let (state, step) = state.request(false, true);
    assert_eq!(step, Step::Wait);
    let (state, step) = state.finished(true);
    toggled(step);
    let (_, step) = state.started(false).finished(false);
    assert_eq!(step, Step::Report);
}

#[test]
fn the_user_leaving_full_screen_is_not_undone() {
    let state = Fullscreen::default().started(false);
    assert_eq!(state.finished(false).1, Step::Report);
}

#[test]
fn a_transition_that_never_finishes_stops_holding_later_requests() {
    let state = Fullscreen::default().started(true);
    let (state, step) = state.expired(state.generation(), false);
    assert_eq!(step, Step::Report);
    toggled(state.request(true, false).1);
}

#[test]
fn a_late_timer_for_an_earlier_attempt_does_nothing() {
    let (state, step) = Fullscreen::default().request(true, false);
    let stale = toggled(step);
    let state = state.started(true);
    assert_eq!(state.expired(stale, true).1, Step::Wait);
}
