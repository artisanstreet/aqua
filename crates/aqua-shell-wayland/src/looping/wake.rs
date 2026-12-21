use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::{self, ThreadId};

use rustix::event::{eventfd, EventfdFlags};
use rustix::io::{read, retry_on_intr, write, Errno};

type Loops = HashMap<ThreadId, Weak<Signal>>;

fn loops() -> MutexGuard<'static, Loops> {
    static LOOPS: LazyLock<Mutex<Loops>> = LazyLock::new(Mutex::default);
    LOOPS.lock().unwrap_or_else(PoisonError::into_inner)
}

thread_local! {
    static LOCAL: Result<Arc<Signal>, Errno> = Signal::register();
}

pub(super) struct Signal {
    owner: ThreadId,
    pub(super) fd: OwnedFd,
    pending: AtomicBool,
}

impl Signal {
    fn register() -> Result<Arc<Self>, Errno> {
        let signal = Arc::new(Self {
            owner: thread::current().id(),
            fd: eventfd(0, EventfdFlags::NONBLOCK | EventfdFlags::CLOEXEC)?,
            pending: AtomicBool::new(false),
        });
        loops().insert(signal.owner, Arc::downgrade(&signal));
        Ok(signal)
    }

    pub(super) fn local() -> Result<Arc<Self>, Errno> {
        LOCAL.with(Clone::clone)
    }

    fn notify(&self) {
        if self.pending.swap(true, Ordering::AcqRel) {
            return;
        }
        match retry_on_intr(|| write(&self.fd, &1u64.to_ne_bytes())) {
            Ok(8) | Err(Errno::AGAIN) => {}
            Ok(count) => unreachable!("eventfd writes eight bytes, wrote {count}"),
            Err(error) => {
                self.pending.store(false, Ordering::Release);
                eprintln!("aqua: waking Wayland loop {:?}: {error}", self.owner);
            }
        }
    }

    pub(super) fn drain(&self) -> Result<bool, Errno> {
        let mut buffer = [0u8; 8];
        match retry_on_intr(|| read(&self.fd, &mut buffer)) {
            Ok(8) => {
                self.pending.store(false, Ordering::Release);
                Ok(true)
            }
            Ok(count) => unreachable!("eventfd reads eight bytes, read {count}"),
            Err(Errno::AGAIN) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

impl Drop for Signal {
    fn drop(&mut self) {
        loops().remove(&self.owner);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Waker {
    owner: ThreadId,
}

impl Waker {
    pub fn current() -> Self {
        LOCAL.with(|_| Self {
            owner: thread::current().id(),
        })
    }

    pub fn wake(&self) {
        if self.owner == thread::current().id() {
            LOCAL.with(|signal| match signal {
                Ok(signal) => signal.notify(),
                Err(error) => eprintln!(
                    "aqua: creating Wayland loop signal for {:?}: {error}",
                    self.owner
                ),
            });
        } else {
            let signal = loops().get(&self.owner).and_then(Weak::upgrade);
            if let Some(signal) = signal {
                signal.notify();
            }
        }
    }
}
