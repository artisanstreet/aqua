use std::cell::OnceCell;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use aqua_core::ClickSettings;
use aqua_portal::prefs::Preferences;
use aqua_protocol::prefs::{DesktopText, SystemPrefs};
use aqua_shell_wayland::Waker;

static PREFERENCES: OnceLock<Preferences> = OnceLock::new();

struct Follower(Waker);

thread_local! {
    static FOLLOWER: OnceCell<Follower> = const { OnceCell::new() };
}

fn followers() -> MutexGuard<'static, Vec<Waker>> {
    static FOLLOWERS: Mutex<Vec<Waker>> = Mutex::new(Vec::new());
    FOLLOWERS.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Drop for Follower {
    fn drop(&mut self) {
        followers().retain(|waker| waker != &self.0);
    }
}

fn preferences() -> &'static Preferences {
    PREFERENCES.get_or_init(|| {
        Preferences::start(Arc::new(|| {
            for waker in followers().iter() {
                waker.wake();
            }
        }))
    })
}

pub fn follow_changes(waker: Waker) {
    FOLLOWER.with(|follower| {
        follower.get_or_init(|| {
            followers().push(waker);
            waker.wake();
            Follower(waker)
        });
    });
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
