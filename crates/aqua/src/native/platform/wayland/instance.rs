use std::cell::RefCell;
use std::ffi::OsString;
use std::rc::{Rc, Weak};
use std::sync::mpsc::{sync_channel, Receiver, TrySendError};
use std::sync::Arc;

use aqua_portal::instance::{self, DeliveryError};
pub use aqua_portal::instance::{ClaimError, SecondLaunch};
use aqua_protocol::WindowId;
use aqua_shell::AppId;
pub use aqua_shell_wayland::open_url;
use aqua_shell_wayland::{Unsupported, Waker, Window};

pub type LaunchHandler = Box<dyn Fn(SecondLaunch)>;

const MAX_PENDING: usize = 32;

#[derive(Debug)]
pub enum Claim {
    First(FirstInstance),
    Done,
}

pub struct FirstInstance {
    owner: instance::FirstInstance,
    _launches: Rc<Launches>,
}

impl std::fmt::Debug for FirstInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.owner.fmt(f)
    }
}

struct Launches {
    arrived: Receiver<SecondLaunch>,
    handler: LaunchHandler,
}

thread_local! {
    static LAUNCHES: RefCell<Vec<Weak<Launches>>> = const { RefCell::new(Vec::new()) };
}

pub fn claim(
    app_id: &AppId,
    arguments: impl IntoIterator<Item = OsString>,
    on_launch: LaunchHandler,
) -> Result<Claim, ClaimError> {
    let bus = aqua_portal::Bus::session().map_err(|source| ClaimError::Bus {
        app_id: app_id.clone(),
        source,
    })?;
    let token = std::env::var_os("XDG_ACTIVATION_TOKEN");
    let launch = instance::this_launch(app_id, arguments, token.as_deref())?;
    let (sender, arrived) = sync_channel(MAX_PENDING);
    let waker = Waker::current();
    let claim = instance::claim_on(
        &bus,
        app_id,
        launch,
        Arc::new(move |launch| match sender.try_send(launch) {
            Ok(()) => {
                waker.wake();
                Ok(())
            }
            Err(TrySendError::Full(_)) => Err(DeliveryError::Busy),
            Err(TrySendError::Disconnected(_)) => Err(DeliveryError::Closed),
        }),
    )?;
    match claim {
        instance::Claim::Done => Ok(Claim::Done),
        instance::Claim::First(owner) => {
            let launches = Rc::new(Launches {
                arrived,
                handler: on_launch,
            });
            LAUNCHES.with_borrow_mut(|listeners| {
                listeners.retain(|listener| listener.strong_count() != 0);
                listeners.push(Rc::downgrade(&launches));
            });
            Ok(Claim::First(FirstInstance {
                owner,
                _launches: launches,
            }))
        }
    }
}

pub(crate) fn deliver() {
    let listeners = LAUNCHES.with_borrow(Clone::clone);
    for launches in listeners.iter().filter_map(Weak::upgrade) {
        for launch in launches.arrived.try_iter().take(MAX_PENDING) {
            (launches.handler)(launch);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ActivateError {
    #[error("window {0:?} is closed")]
    Closed(WindowId),
    #[error(transparent)]
    Unsupported(#[from] Unsupported),
}

pub fn activate(window: WindowId, launch: &SecondLaunch) -> Result<(), ActivateError> {
    let window = Window::find(window).ok_or(ActivateError::Closed(window))?;
    match launch.activation_token() {
        Some(token) => window.activate_with_token(token),
        None => window.activate(),
    }?;
    Ok(())
}
