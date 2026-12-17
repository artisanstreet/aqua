use std::cell::RefCell;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, MainThreadOnly};
use objc2_authentication_services::{
    ASWebAuthenticationPresentationContextProviding, ASWebAuthenticationSession,
};
use objc2_foundation::{MainThreadMarker, NSError, NSObjectProtocol, NSString, NSURL};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebSignInEnd {
    Returned(String),
    Dismissed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WebSignInError {
    #[error("the sign-in address is not a valid URL")]
    InvalidUrl,
    #[error("the sign-in page could not be shown")]
    NotShown,
}

struct Open {
    session: Retained<ASWebAuthenticationSession>,
    _anchor: Retained<Anchor>,
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaWebSignInAnchor"]
    struct Anchor;

    unsafe impl NSObjectProtocol for Anchor {}

    unsafe impl ASWebAuthenticationPresentationContextProviding for Anchor {
        #[unsafe(method_id(presentationAnchorForWebAuthenticationSession:))]
        fn anchor(&self, _session: &ASWebAuthenticationSession) -> Retained<NSObject> {
            crate::controller::anchor()
                .expect("invariant: a sign-in page opens from a visible window")
        }
    }
);

impl Anchor {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

pub fn open(
    address: &str,
    callback_scheme: &str,
    ended: impl Fn(WebSignInEnd) + 'static,
) -> Result<(), WebSignInError> {
    let mtm = crate::window::marker();
    let url =
        NSURL::URLWithString(&NSString::from_str(address)).ok_or(WebSignInError::InvalidUrl)?;
    let completed = RcBlock::new(move |returned: *mut NSURL, _error: *mut NSError| {
        OPEN.take();
        let address = unsafe { returned.as_ref() }.and_then(|url| url.absoluteString());
        ended(match address {
            Some(address) => WebSignInEnd::Returned(address.to_string()),
            None => WebSignInEnd::Dismissed,
        });
        aqua_shell_apple::looping::nudge();
    });
    #[allow(deprecated)]
    let session = unsafe {
        ASWebAuthenticationSession::initWithURL_callbackURLScheme_completionHandler(
            ASWebAuthenticationSession::alloc(),
            &url,
            Some(&NSString::from_str(callback_scheme)),
            RcBlock::as_ptr(&completed),
        )
    };
    let anchor = Anchor::new(mtm);
    unsafe { session.setPresentationContextProvider(Some(ProtocolObject::from_ref(&*anchor))) };
    OPEN.set(Some(Open {
        session: session.clone(),
        _anchor: anchor,
    }));
    match unsafe { session.start() } {
        true => Ok(()),
        false => {
            OPEN.take();
            Err(WebSignInError::NotShown)
        }
    }
}

pub fn close() {
    if let Some(open) = OPEN.take() {
        unsafe { open.session.cancel() };
    }
}
