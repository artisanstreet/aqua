use std::cell::{Cell, RefCell};

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadOnly};
use objc2_authentication_services::{
    ASAuthorization, ASAuthorizationController, ASAuthorizationControllerDelegate,
    ASAuthorizationControllerPresentationContextProviding, ASAuthorizationError,
    ASAuthorizationPlatformPublicKeyCredentialAssertion,
    ASAuthorizationPlatformPublicKeyCredentialDescriptor,
    ASAuthorizationPlatformPublicKeyCredentialProvider,
    ASAuthorizationPlatformPublicKeyCredentialRegistration,
    ASAuthorizationPublicKeyCredentialAssertion, ASAuthorizationPublicKeyCredentialRegistration,
    ASAuthorizationPublicKeyCredentialUserVerificationPreferenceRequired, ASAuthorizationRequest,
    ASPublicKeyCredential,
};
use objc2_foundation::{MainThreadMarker, NSArray, NSData, NSError, NSObjectProtocol, NSString};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewPasskey {
    pub relying_party: String,
    pub challenge: Vec<u8>,
    pub user_handle: Vec<u8>,
    pub user_name: String,
    pub display_name: String,
    pub existing: Vec<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasskeyChallenge {
    pub relying_party: String,
    pub challenge: Vec<u8>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct CreatedPasskey {
    pub credential_id: Vec<u8>,
    pub client_data: Vec<u8>,
    pub attestation: Vec<u8>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct SignedChallenge {
    pub credential_id: Vec<u8>,
    pub client_data: Vec<u8>,
    pub authenticator_data: Vec<u8>,
    pub signature: Vec<u8>,
    pub user_handle: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PasskeyError {
    #[error("the passkey prompt was dismissed")]
    Cancelled,
    #[error("this device already has a passkey for the account")]
    AlreadyRegistered,
    #[error("another passkey prompt is open")]
    Busy,
    #[error("the passkey provider answered with another kind of credential")]
    UnexpectedCredential,
    #[error("the passkey request failed with code {code}: {message}")]
    Failed { code: isize, message: String },
}

type Answer<T> = Box<dyn FnOnce(Result<T, PasskeyError>) + Send>;

enum Pending {
    Create(Answer<CreatedPasskey>),
    Sign(Answer<SignedChallenge>),
}

impl Pending {
    fn fail(self, error: PasskeyError) {
        match self {
            Pending::Create(answer) => answer(Err(error)),
            Pending::Sign(answer) => answer(Err(error)),
        }
    }
}

struct Ceremony {
    controller: Retained<ASAuthorizationController>,
    _delegate: Retained<PasskeyDelegate>,
}

thread_local! {
    static CEREMONY: RefCell<Option<Ceremony>> = const { RefCell::new(None) };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaPasskeyDelegate"]
    #[ivars = Cell<Option<Pending>>]
    struct PasskeyDelegate;

    unsafe impl NSObjectProtocol for PasskeyDelegate {}

    unsafe impl ASAuthorizationControllerDelegate for PasskeyDelegate {
        #[unsafe(method(authorizationController:didCompleteWithAuthorization:))]
        fn completed(
            &self,
            _controller: &ASAuthorizationController,
            authorization: &ASAuthorization,
        ) {
            self.finish(|pending| match pending {
                Pending::Create(answer) => answer(created(authorization)),
                Pending::Sign(answer) => answer(signed(authorization)),
            });
        }

        #[unsafe(method(authorizationController:didCompleteWithError:))]
        fn failed(&self, _controller: &ASAuthorizationController, error: &NSError) {
            let error = match ASAuthorizationError(error.code()) {
                ASAuthorizationError::Canceled => PasskeyError::Cancelled,
                ASAuthorizationError::MatchedExcludedCredential => {
                    PasskeyError::AlreadyRegistered
                }
                ASAuthorizationError(code) => PasskeyError::Failed {
                    code,
                    message: error.localizedDescription().to_string(),
                },
            };
            self.finish(|pending| pending.fail(error));
        }
    }

    unsafe impl ASAuthorizationControllerPresentationContextProviding for PasskeyDelegate {
        #[unsafe(method_id(presentationAnchorForAuthorizationController:))]
        fn anchor(&self, _controller: &ASAuthorizationController) -> Retained<NSObject> {
            crate::controller::anchor()
                .expect("invariant: a passkey prompt opens from a visible window")
        }
    }
);

impl PasskeyDelegate {
    fn new(mtm: MainThreadMarker, pending: Pending) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Cell::new(Some(pending)));
        unsafe { msg_send![super(this), init] }
    }

    fn finish(&self, answer: impl FnOnce(Pending)) {
        CEREMONY.take();
        if let Some(pending) = self.ivars().take() {
            answer(pending);
        }
        aqua_shell_apple::looping::nudge();
    }
}

fn credential(authorization: &ASAuthorization) -> Retained<AnyObject> {
    unsafe { msg_send![authorization, credential] }
}

fn created(authorization: &ASAuthorization) -> Result<CreatedPasskey, PasskeyError> {
    let credential = credential(authorization);
    let registration = credential
        .downcast_ref::<ASAuthorizationPlatformPublicKeyCredentialRegistration>()
        .ok_or(PasskeyError::UnexpectedCredential)?;
    unsafe {
        Ok(CreatedPasskey {
            credential_id: registration.credentialID().to_vec(),
            client_data: registration.rawClientDataJSON().to_vec(),
            attestation: registration
                .rawAttestationObject()
                .ok_or(PasskeyError::UnexpectedCredential)?
                .to_vec(),
        })
    }
}

fn signed(authorization: &ASAuthorization) -> Result<SignedChallenge, PasskeyError> {
    let credential = credential(authorization);
    let assertion = credential
        .downcast_ref::<ASAuthorizationPlatformPublicKeyCredentialAssertion>()
        .ok_or(PasskeyError::UnexpectedCredential)?;
    unsafe {
        Ok(SignedChallenge {
            credential_id: assertion.credentialID().to_vec(),
            client_data: assertion.rawClientDataJSON().to_vec(),
            authenticator_data: assertion.rawAuthenticatorData().to_vec(),
            signature: assertion.signature().to_vec(),
            user_handle: assertion.userID().to_vec(),
        })
    }
}

fn provider(relying_party: &str) -> Retained<ASAuthorizationPlatformPublicKeyCredentialProvider> {
    unsafe {
        ASAuthorizationPlatformPublicKeyCredentialProvider::initWithRelyingPartyIdentifier(
            ASAuthorizationPlatformPublicKeyCredentialProvider::alloc(),
            &NSString::from_str(relying_party),
        )
    }
}

fn perform(request: &ASAuthorizationRequest, pending: Pending) {
    let mtm = crate::window::marker();
    if CEREMONY.with_borrow(Option::is_some) {
        pending.fail(PasskeyError::Busy);
        return;
    }
    let delegate = PasskeyDelegate::new(mtm, pending);
    let controller = unsafe {
        ASAuthorizationController::initWithAuthorizationRequests(
            ASAuthorizationController::alloc(),
            &NSArray::from_slice(&[request]),
        )
    };
    unsafe {
        controller.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        controller.setPresentationContextProvider(Some(ProtocolObject::from_ref(&*delegate)));
    }
    CEREMONY.set(Some(Ceremony {
        controller: controller.clone(),
        _delegate: delegate,
    }));
    unsafe { controller.performRequests() };
}

pub fn create(
    passkey: NewPasskey,
    answer: impl FnOnce(Result<CreatedPasskey, PasskeyError>) + Send + 'static,
) {
    DispatchQueue::main().exec_async(move || request_creation(&passkey, Box::new(answer)));
}

fn request_creation(passkey: &NewPasskey, answer: Answer<CreatedPasskey>) {
    let request = unsafe {
        let request = provider(&passkey.relying_party)
            .createCredentialRegistrationRequestWithChallenge_name_userID(
                &NSData::with_bytes(&passkey.challenge),
                &NSString::from_str(&passkey.user_name),
                &NSData::with_bytes(&passkey.user_handle),
            );
        let _: () =
            msg_send![&request, setDisplayName: &*NSString::from_str(&passkey.display_name)];
        let _: () = msg_send![
            &request,
            setUserVerificationPreference:
                ASAuthorizationPublicKeyCredentialUserVerificationPreferenceRequired
        ];
        if objc2::available!(ios = 17.4) {
            let excluded: Vec<_> = passkey
                .existing
                .iter()
                .map(|credential| {
                    ASAuthorizationPlatformPublicKeyCredentialDescriptor::initWithCredentialID(
                        ASAuthorizationPlatformPublicKeyCredentialDescriptor::alloc(),
                        &NSData::with_bytes(credential),
                    )
                })
                .collect();
            let excluded = NSArray::from_retained_slice(&excluded);
            let _: () = msg_send![&request, setExcludedCredentials: &*excluded];
        }
        request
    };
    perform(&request, Pending::Create(answer));
}

pub fn sign(
    challenge: PasskeyChallenge,
    answer: impl FnOnce(Result<SignedChallenge, PasskeyError>) + Send + 'static,
) {
    DispatchQueue::main().exec_async(move || request_signature(&challenge, Box::new(answer)));
}

fn request_signature(challenge: &PasskeyChallenge, answer: Answer<SignedChallenge>) {
    let request = unsafe {
        let request = provider(&challenge.relying_party)
            .createCredentialAssertionRequestWithChallenge(&NSData::with_bytes(
                &challenge.challenge,
            ));
        let _: () = msg_send![
            &request,
            setUserVerificationPreference:
                ASAuthorizationPublicKeyCredentialUserVerificationPreferenceRequired
        ];
        request
    };
    perform(&request, Pending::Sign(answer));
}

pub fn cancel() {
    DispatchQueue::main().exec_async(|| {
        let controller =
            CEREMONY.with_borrow(|ceremony| ceremony.as_ref().map(|open| open.controller.clone()));
        if let Some(controller) = controller {
            unsafe { controller.cancel() };
        }
    });
}
