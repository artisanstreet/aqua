use std::sync::{Arc, Mutex, PoisonError};

use aqua_protocol::{BadgeError, TaskbarBadge, WindowId};
use aqua_shell_wayland::Waker;

use crate::desktop::DesktopFailure;

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    Desktop(DesktopFailure),
    Badge {
        window: WindowId,
        badge: Option<TaskbarBadge>,
        error: BadgeError,
    },
}

thread_local! {
    static WAITING: Arc<Mutex<Vec<Failure>>> = Arc::default();
}

pub fn reporter() -> impl Fn(Failure) + Send + Sync + 'static {
    let waker = Waker::current();
    let waiting = WAITING.with(Arc::clone);
    move |failure| {
        waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(failure);
        waker.wake();
    }
}

pub fn take() -> Vec<Failure> {
    WAITING.with(|waiting| {
        std::mem::take(&mut *waiting.lock().unwrap_or_else(PoisonError::into_inner))
    })
}
