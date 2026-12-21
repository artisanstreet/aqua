use std::cell::RefCell;
use std::sync::{Arc, Weak};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::runtime::Bool;
use objc2_foundation::{MainThreadMarker, NSData, NSError};
use objc2_ui_kit::UIApplication;
use objc2_user_notifications::{UNAuthorizationOptions, UNUserNotificationCenter};

#[derive(Debug, thiserror::Error)]
pub enum RegistrationError {
    #[error("register for remote notifications on the main thread")]
    WrongThread,
    #[error("authorize remote notifications ({domain} {code})")]
    Permission { domain: String, code: isize },
    #[error("register with Apple Push Notification service ({domain} {code})")]
    Provider { domain: String, code: isize },
}

pub enum Authorization {
    Granted(Vec<u8>),
    Denied,
}

type Handler = dyn Fn(Result<Authorization, RegistrationError>) + Send + Sync;

thread_local! {
    static ACTIVE: RefCell<Option<Weak<Handler>>> = const { RefCell::new(None) };
}

#[must_use]
pub struct Registration {
    _handler: Arc<Handler>,
}

fn current() -> Option<Arc<Handler>> {
    ACTIVE.with_borrow(|slot| slot.as_ref().and_then(Weak::upgrade))
}

pub fn register(
    handle: impl Fn(Result<Authorization, RegistrationError>) + Send + Sync + 'static,
) -> Result<Registration, RegistrationError> {
    MainThreadMarker::new().ok_or(RegistrationError::WrongThread)?;
    let handler: Arc<Handler> = Arc::new(handle);
    let weak = Arc::downgrade(&handler);
    ACTIVE.set(Some(weak.clone()));
    let answer = RcBlock::new(move |granted: Bool, error: *mut NSError| {
        let pending = weak.clone();
        let result = match unsafe { error.as_ref() } {
            Some(error) => Err(RegistrationError::Permission {
                domain: error.domain().to_string(),
                code: error.code(),
            }),
            None => Ok(granted.as_bool()),
        };
        DispatchQueue::main().exec_async(move || {
            if let Some(handler) = current()
                && Weak::ptr_eq(&pending, &Arc::downgrade(&handler))
            {
                match result {
                    Ok(true) => {
                        let main = MainThreadMarker::new()
                            .expect("invariant: the main queue runs on the UIKit thread");
                        UIApplication::sharedApplication(main).registerForRemoteNotifications();
                    }
                    Ok(false) => handler(Ok(Authorization::Denied)),
                    Err(error) => handler(Err(error)),
                }
            }
        });
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert
                | UNAuthorizationOptions::Badge
                | UNAuthorizationOptions::Sound,
            &answer,
        );
    Ok(Registration { _handler: handler })
}

pub(crate) fn registered(device: &NSData) {
    if let Some(handler) = current() {
        handler(Ok(Authorization::Granted(device.to_vec())));
    }
}

pub(crate) fn failed(error: &NSError) {
    if let Some(handler) = current() {
        handler(Err(RegistrationError::Provider {
            domain: error.domain().to_string(),
            code: error.code(),
        }));
    }
}
