use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{mpsc, Arc, OnceLock};

use aqua_reactive::Stored;
use aqua_shell::notifications::{
    Notification, NotificationError, NotificationResponse, ResponseHandler,
};

use crate::mailbox::SendError;

type Wake = crate::mailbox::Sender<()>;
type Callback = Rc<dyn Fn(NotificationResponse)>;

pub(super) struct Responses {
    arrived: Receiver<NotificationResponse>,
    sender: Sender<NotificationResponse>,
    wake: Arc<OnceLock<Wake>>,
    callback: Option<Callback>,
}

impl Responses {
    pub(super) fn new() -> Self {
        let (sender, arrived) = mpsc::channel();
        Self {
            arrived,
            sender,
            wake: Arc::default(),
            callback: None,
        }
    }

    fn handler(&self) -> ResponseHandler {
        let sender = self.sender.clone();
        let wake = Arc::clone(&self.wake);
        Arc::new(move |response| {
            if sender.send(response).is_ok() {
                rouse(&wake);
            }
        })
    }

    fn next(&self) -> Option<(Callback, NotificationResponse)> {
        let callback = self.callback.clone()?;
        Some((callback, self.arrived.try_recv().ok()?))
    }
}

fn rouse(wake: &OnceLock<Wake>) {
    if let Some(wake) = wake.get() {
        match wake.send(()) {
            Ok(()) | Err(SendError::Full(()) | SendError::Closed(())) => {}
        }
    }
}

#[derive(Clone, Copy)]
pub struct NotificationService {
    pub(super) center: Stored<system::Center>,
    pub(super) responses: Stored<Rc<RefCell<Responses>>>,
}

impl NotificationService {
    pub fn enable(self) -> Result<(), NotificationError> {
        let handler = self.responses.get().borrow().handler();
        self.center.update(|center| center.enable(handler))
    }

    pub fn send(self, notification: Notification) -> Result<(), NotificationError> {
        let handler = self.responses.get().borrow().handler();
        self.center
            .update(|center| center.send(handler, notification))
    }

    pub fn on_response(self, callback: impl Fn(NotificationResponse) + 'static) {
        let responses = self.responses.get();
        responses.borrow_mut().callback = Some(Rc::new(callback));
        rouse(&responses.borrow().wake);
    }

    pub(super) fn bind(self, wake: Wake) {
        self.responses.get().borrow().wake.get_or_init(|| wake);
    }

    pub(super) fn dispatch(self) {
        let responses = self.responses.get();
        loop {
            let next = responses.borrow().next();
            match next {
                Some((callback, response)) => callback(response),
                None => break,
            }
        }
    }
}

#[cfg(any(windows, target_os = "linux", target_vendor = "apple"))]
pub(super) mod system {
    #[cfg(target_os = "linux")]
    use aqua_portal::notifications::NotificationCenter;
    use aqua_shell::notifications::{
        AppIdentity, Notification, NotificationError, ResponseHandler,
    };
    #[cfg(windows)]
    use aqua_shell_win32::notifications::NotificationCenter;

    #[cfg(target_vendor = "apple")]
    use crate::native::platform::shell::notifications::NotificationCenter;
    use crate::ResolvedConfig;

    pub(in crate::services) enum Center {
        Idle(Result<AppIdentity, NotificationError>),
        Running(NotificationCenter),
    }

    impl Center {
        pub(in crate::services) fn new(config: &ResolvedConfig) -> Self {
            Self::Idle(
                config
                    .runtime
                    .app_id
                    .as_ref()
                    .ok_or(NotificationError::InvalidIdentity)
                    .and_then(|id| AppIdentity::new(id.as_str(), &config.runtime.window.title)),
            )
        }

        fn running(
            &mut self,
            handler: ResponseHandler,
        ) -> Result<&mut NotificationCenter, NotificationError> {
            if let Self::Idle(identity) = self {
                *self = Self::Running(NotificationCenter::new(identity.clone()?, handler)?);
            }
            match self {
                Self::Running(center) => Ok(center),
                Self::Idle(_) => unreachable!("invariant: the notification center was started"),
            }
        }

        pub(super) fn enable(&mut self, handler: ResponseHandler) -> Result<(), NotificationError> {
            self.running(handler).map(drop)
        }

        pub(super) fn send(
            &mut self,
            handler: ResponseHandler,
            notification: Notification,
        ) -> Result<(), NotificationError> {
            self.running(handler)?.show(notification)
        }
    }
}

#[cfg(not(any(windows, target_os = "linux", target_vendor = "apple")))]
pub(super) mod system {
    use aqua_shell::notifications::{Notification, NotificationError, ResponseHandler};

    use crate::ResolvedConfig;

    pub(in crate::services) struct Center;

    impl Center {
        pub(in crate::services) fn new(_config: &ResolvedConfig) -> Self {
            Self
        }

        pub(super) fn enable(
            &mut self,
            _handler: ResponseHandler,
        ) -> Result<(), NotificationError> {
            Err(NotificationError::Unsupported)
        }

        pub(super) fn send(
            &mut self,
            _handler: ResponseHandler,
            _notification: Notification,
        ) -> Result<(), NotificationError> {
            Err(NotificationError::Unsupported)
        }
    }
}

#[cfg(all(test, target_os = "linux", feature = "host"))]
#[path = "../../tests/services/notifications.rs"]
mod tests;
