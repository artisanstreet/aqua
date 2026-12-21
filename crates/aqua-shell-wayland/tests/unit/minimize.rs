use super::{Configured, Minimize};

const FOCUSED: Configured = Configured {
    was_activated: true,
    activated: true,
    suspended: false,
};
const BLURRED: Configured = Configured {
    was_activated: true,
    activated: false,
    suspended: false,
};
const HIDDEN: Configured = Configured {
    was_activated: false,
    activated: false,
    suspended: true,
};
const REFOCUSED: Configured = Configured {
    was_activated: false,
    activated: true,
    suspended: false,
};

fn after(start: Minimize, seen: &[Configured]) -> Minimize {
    seen.iter()
        .fold(start, |state, configured| state.configured(*configured))
}

#[test]
fn a_requested_minimize_counts_once_the_compositor_suspends_the_window() {
    assert_eq!(
        after(Minimize::Asked, &[FOCUSED, BLURRED]),
        Minimize::Asked,
        "losing focus alone is not a minimize"
    );
    assert_eq!(
        after(Minimize::Asked, &[BLURRED, HIDDEN]),
        Minimize::Minimized
    );
    assert_eq!(
        after(Minimize::Minimized, &[HIDDEN, REFOCUSED]),
        Minimize::Shown
    );
}

#[test]
fn a_window_hidden_without_a_minimize_request_is_not_minimized() {
    assert_eq!(after(Minimize::Shown, &[BLURRED, HIDDEN]), Minimize::Shown);
    assert_eq!(
        after(Minimize::Asked, &[BLURRED, REFOCUSED, BLURRED, HIDDEN]),
        Minimize::Shown,
        "an ignored request does not turn a later workspace switch into a minimize"
    );
}
