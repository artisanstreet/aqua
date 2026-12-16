use super::activation::Activation;
use super::store::{
    claim_activation, generate_token, now_secs, remove_current, ActiveEntry, TokenStore,
    DEFAULT_TTL_SECS,
};
use super::{
    native_tag, AppIdentity, Notification, NotificationError, NotificationResponse, ResponseHandler,
};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use windows::core::{h, IInspectable, Interface, HSTRING};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::UI::Notifications::{
    ToastActivatedEventArgs, ToastDismissedEventArgs, ToastFailedEventArgs, ToastNotification,
    ToastNotificationManager, ToastNotifier,
};

type Active = Arc<Mutex<HashMap<String, ActiveEntry<ToastNotification>>>>;

struct Native {
    notifier: ToastNotifier,
    _apartment: crate::apartment::Apartment,
}

pub struct NotificationCenter {
    app: AppIdentity,
    identity: HSTRING,
    native: Option<Native>,
    active: Active,
    store: TokenStore,
    generation: u64,
    response: ResponseHandler,
    _receiver: super::activation::Receiver,
}

const EVER_SHOWN: &str = "EverShown";

fn registry_path(identifier: &str) -> String {
    format!(r"Software\Classes\AppUserModelId\{identifier}")
}

fn ever_shown(identifier: &str) -> bool {
    windows_registry::CURRENT_USER
        .open(registry_path(identifier))
        .and_then(|key| key.get_u32(EVER_SHOWN))
        .is_ok_and(|value| value != 0)
}

fn needs_history_clear(native_ready: bool, had_active: bool, ever_shown: bool) -> bool {
    native_ready || had_active || ever_shown
}

fn native_error(error: impl std::fmt::Display) -> NotificationError {
    NotificationError::Native(error.to_string())
}

impl NotificationCenter {
    pub fn new(
        identity: AppIdentity,
        response: ResponseHandler,
    ) -> Result<Self, NotificationError> {
        let key = windows_registry::CURRENT_USER
            .create(registry_path(identity.identifier()))
            .map_err(native_error)?;
        key.set_string("DisplayName", identity.name())
            .map_err(native_error)?;
        let exe = std::env::current_exe().map_err(native_error)?;
        super::activation::register_protocol(&exe)?;
        let active: Active = Arc::new(Mutex::new(HashMap::new()));
        let store = TokenStore::for_identifier(identity.identifier());
        let validate_active = Arc::clone(&active);
        let validate_store = store.clone();
        let validate = Arc::new(move |activation: &Activation| {
            let claimed = claim_activation(
                &validate_active,
                &activation.response.tag,
                &activation.token,
                activation.response.action_id.as_deref(),
            );
            claimed
                && validate_store.verify_and_consume(
                    &activation.response.tag,
                    &activation.token,
                    activation.response.action_id.as_deref(),
                    now_secs(),
                )
        });
        let receiver =
            super::activation::Receiver::create(identity.identifier(), response.clone(), validate)?;
        let app = identity.clone();
        let identity = HSTRING::from(identity.identifier());
        unsafe { SetCurrentProcessExplicitAppUserModelID(&identity) }.map_err(native_error)?;
        Ok(Self {
            app,
            identity,
            native: None,
            active,
            store,
            generation: 0,
            response,
            _receiver: receiver,
        })
    }

    fn notifier(&mut self) -> Result<ToastNotifier, NotificationError> {
        if self.native.is_none() {
            let apartment = crate::apartment::Apartment::new().map_err(native_error)?;
            let notifier = ToastNotificationManager::CreateToastNotifierWithId(&self.identity)
                .map_err(native_error)?;
            self.native = Some(Native {
                notifier,
                _apartment: apartment,
            });
        }
        self.native
            .as_ref()
            .map(|native| native.notifier.clone())
            .ok_or_else(|| NotificationError::Native("notifier unavailable".into()))
    }

    pub fn show(&mut self, notification: Notification) -> Result<(), NotificationError> {
        let token = generate_token()?;
        let xml = notification.xml_for(Some((&self.app, &token)))?;
        let actions: HashSet<String> = notification
            .actions
            .iter()
            .map(|action| action.id.clone())
            .collect();
        let notifier = self.notifier()?;
        if let Ok(key) = windows_registry::CURRENT_USER.create(registry_path(self.app.identifier()))
        {
            let _ = key.set_u32(EVER_SHOWN, 1);
        }
        {
            let active = self
                .active
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if active.len() >= 256 && !active.contains_key(&notification.tag) {
                return Err(NotificationError::TooManyActive);
            }
        }
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| NotificationError::Native("notification generation exhausted".into()))?;
        let generation = self.generation;
        let document = XmlDocument::new().map_err(native_error)?;
        document
            .LoadXml(&HSTRING::from(xml))
            .map_err(native_error)?;
        let toast = ToastNotification::CreateToastNotification(&document).map_err(native_error)?;
        toast
            .SetTag(&HSTRING::from(notification.native_tag()))
            .map_err(native_error)?;
        toast.SetGroup(h!("aqua")).map_err(native_error)?;

        let active = Arc::downgrade(&self.active);
        let tag = notification.tag.clone();
        let token_for_activated = token.clone();
        let store_for_activated = self.store.clone();
        let response = self.response.clone();
        toast
            .Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
                move |_, arguments| {
                    let current = active
                        .upgrade()
                        .is_some_and(|active| remove_current(&active, &tag, generation));
                    if !current {
                        return Ok(());
                    }
                    let action_id = arguments
                        .as_ref()
                        .and_then(|arguments| arguments.cast::<ToastActivatedEventArgs>().ok())
                        .and_then(|arguments| arguments.Arguments().ok())
                        .filter(|arguments| !arguments.is_empty())
                        .map(|arguments| arguments.to_string());
                    if !store_for_activated.verify_and_consume(
                        &tag,
                        &token_for_activated,
                        action_id.as_deref(),
                        now_secs(),
                    ) {
                        return Ok(());
                    }
                    response(NotificationResponse {
                        tag: tag.clone(),
                        action_id,
                    });
                    Ok(())
                },
            ))
            .map_err(native_error)?;

        let active = Arc::downgrade(&self.active);
        let tag = notification.tag.clone();
        let token_for_dismissed = token.clone();
        let store_for_dismissed = self.store.clone();
        toast
            .Dismissed(&TypedEventHandler::<
                ToastNotification,
                ToastDismissedEventArgs,
            >::new(move |_, _| {
                if let Some(active) = active.upgrade()
                    && remove_current(&active, &tag, generation)
                {
                    let _ =
                        store_for_dismissed.remove_token(&tag, &token_for_dismissed, now_secs());
                }
                Ok(())
            }))
            .map_err(native_error)?;

        let active = Arc::downgrade(&self.active);
        let tag = notification.tag.clone();
        let token_for_failed = token.clone();
        let store_for_failed = self.store.clone();
        toast
            .Failed(
                &TypedEventHandler::<ToastNotification, ToastFailedEventArgs>::new(move |_, _| {
                    if let Some(active) = active.upgrade()
                        && remove_current(&active, &tag, generation)
                    {
                        let _ = store_for_failed.remove_token(&tag, &token_for_failed, now_secs());
                    }
                    Ok(())
                }),
            )
            .map_err(native_error)?;

        let previous = self
            .active
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&notification.tag);
        if let Some(entry) = previous {
            notifier.Hide(&entry.toast).map_err(native_error)?;
        }
        self.store
            .record(
                &notification.tag,
                &token,
                &actions,
                now_secs(),
                DEFAULT_TTL_SECS,
            )
            .map_err(native_error)?;
        self.active
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(
                notification.tag.clone(),
                ActiveEntry {
                    generation,
                    token: token.clone(),
                    actions: actions.clone(),
                    toast: toast.clone(),
                },
            );
        if let Err(error) = notifier.Show(&toast) {
            remove_current(&self.active, &notification.tag, generation);
            let _ = self
                .store
                .remove_token(&notification.tag, &token, now_secs());
            return Err(native_error(error));
        }
        Ok(())
    }

    pub fn withdraw(&mut self, tag: &str) -> Result<(), NotificationError> {
        let previous = self
            .active
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(tag);
        let _ = self.store.remove_tag(tag, now_secs());
        if !needs_history_clear(
            self.native.is_some(),
            previous.is_some(),
            ever_shown(self.app.identifier()),
        ) {
            return Ok(());
        }
        let hidden = match previous {
            Some(entry) => self.notifier()?.Hide(&entry.toast),
            None => Ok(()),
        };
        let history = ToastNotificationManager::History().and_then(|history| {
            history.RemoveGroupedTagWithId(
                &HSTRING::from(native_tag(tag)),
                h!("aqua"),
                &self.identity,
            )
        });
        hidden.and(history).map_err(native_error)
    }
}
