use std::sync::{Mutex, MutexGuard, PoisonError};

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

static WAITING: Mutex<Vec<Failure>> = Mutex::new(Vec::new());

fn waiting() -> MutexGuard<'static, Vec<Failure>> {
    WAITING.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn report(failure: Failure) {
    waiting().push(failure);
    Waker::current().wake();
}

pub fn take() -> Vec<Failure> {
    std::mem::take(&mut *waiting())
}
