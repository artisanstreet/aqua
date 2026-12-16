use std::sync::{Arc, OnceLock};

use aqua_core::ClickSettings;
use aqua_portal::prefs::Preferences;
use aqua_protocol::prefs::{DesktopText, SystemPrefs};
use aqua_shell_wayland::Waker;

static PREFERENCES: OnceLock<Preferences> = OnceLock::new();
static WAKER: OnceLock<Waker> = OnceLock::new();

fn preferences() -> &'static Preferences {
    PREFERENCES.get_or_init(|| {
        Preferences::start(Arc::new(|| {
            if let Some(waker) = WAKER.get() {
                waker.wake();
            }
        }))
    })
}

pub fn follow_changes(waker: Waker) {
    if WAKER.set(waker).is_ok() {
        waker.wake();
    }
    preferences();
}

pub fn query() -> SystemPrefs {
    preferences().query()
}

pub fn click_settings() -> ClickSettings {
    preferences().click_settings()
}

pub fn text() -> DesktopText {
    preferences().text()
}
