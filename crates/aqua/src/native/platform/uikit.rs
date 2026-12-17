pub use aqua_shell_uikit::*;

pub mod prefs {
    use std::sync::Arc;

    use aqua_protocol::prefs::SystemPrefs;
    use aqua_shell_uikit::Waker;

    pub fn follow_changes(waker: Waker) {
        aqua_shell_uikit::prefs::follow_changes(Arc::new(move || waker.wake()));
    }

    pub fn query() -> SystemPrefs {
        aqua_shell_uikit::prefs::query()
    }

    pub fn take_changed() -> bool {
        aqua_shell_uikit::prefs::take_changed()
    }
}
