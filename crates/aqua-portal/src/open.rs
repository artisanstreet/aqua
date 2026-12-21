use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::time::Duration;

use aqua_shell::open::{Destination, ExternalTarget};
use futures_lite::{future, StreamExt};
use zbus::message::Type as MessageType;
use zbus::zvariant::{Fd, OwnedObjectPath, OwnedValue, Value};
use zbus::{MatchRule, MessageStream};

use crate::bus::{spawn, SignalStream};
use crate::{Bus, Method, PortalError};

pub use aqua_shell::open::OpenError;

const CALL_TIMEOUT: Duration = Duration::from_secs(3);
const ANSWER_LIMIT: Duration = Duration::from_secs(300);
const REQUEST: &str = "org.freedesktop.portal.Request";
const RESPONSE: &str = "Response";

const fn open_uri(member: &'static str) -> Method {
    Method {
        service: "org.freedesktop.portal.Desktop",
        path: "/org/freedesktop/portal/desktop",
        interface: "org.freedesktop.portal.OpenURI",
        member,
    }
}

const OPEN_URI: Method = open_uri("OpenURI");
const OPEN_FILE: Method = open_uri("OpenFile");
const OPEN_DIRECTORY: Method = open_uri("OpenDirectory");

const SHOW_ITEMS: Method = Method {
    service: "org.freedesktop.FileManager1",
    path: "/org/freedesktop/FileManager1",
    interface: "org.freedesktop.FileManager1",
    member: "ShowItems",
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Origin {
    parent: String,
    activation_token: Option<String>,
}

fn clean(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty() && !text.chars().any(char::is_control)).then(|| text.to_owned())
}

impl Origin {
    pub fn wayland(exported_handle: &str) -> Origin {
        Origin {
            parent: clean(exported_handle)
                .map(|handle| format!("wayland:{handle}"))
                .unwrap_or_default(),
            activation_token: None,
        }
    }

    pub fn with_activation_token(self, token: &str) -> Origin {
        Origin {
            activation_token: clean(token),
            ..self
        }
    }

    pub fn parent(&self) -> &str {
        &self.parent
    }

    fn options(&self) -> HashMap<&'static str, Value<'_>> {
        self.activation_token
            .iter()
            .map(|token| ("activation_token", Value::from(token.as_str())))
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenTarget(ExternalTarget);

enum Prepared {
    Url(String),
    Path(OwnedFd),
    Reveal { file: OwnedFd, uri: String },
}

fn desktop_error(error: PortalError) -> OpenError {
    OpenError::Desktop(error.to_string())
}

fn descriptor(path: &Path) -> Result<OwnedFd, OpenError> {
    rustix::fs::open(
        path,
        rustix::fs::OFlags::PATH | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .map_err(|error| OpenError::Io(error.into()))
}

impl OpenTarget {
    pub fn url(input: &str) -> Result<Self, OpenError> {
        ExternalTarget::url(input).map(Self)
    }

    pub fn path(path: &Path) -> Result<Self, OpenError> {
        ExternalTarget::path(path).map(Self)
    }

    pub fn reveal(path: &Path) -> Result<Self, OpenError> {
        ExternalTarget::reveal(path).map(Self)
    }

    pub fn execute(&self) -> Result<(), OpenError> {
        let bus = Bus::session().map_err(desktop_error)?;
        self.execute_on(&bus, &Origin::default())
    }

    pub fn execute_on(&self, bus: &Bus, origin: &Origin) -> Result<(), OpenError> {
        self.execute_on_wait(bus, origin, CALL_TIMEOUT * 3)
    }

    pub fn execute_on_wait(
        &self,
        bus: &Bus,
        origin: &Origin,
        timeout: Duration,
    ) -> Result<(), OpenError> {
        let prepared = self.prepare()?;
        let (sender, receiver) = std::sync::mpsc::channel();
        let bus = bus.clone();
        let origin = origin.clone();
        spawn(async move {
            let accepted = execute_async(&bus, prepared, &origin).await;
            if sender.send(accepted.map(|_| ())).is_err() {
                eprintln!("aqua: an open request was answered after its caller stopped waiting");
            }
        });
        receiver
            .recv_timeout(timeout)
            .map_err(|error| OpenError::Desktop(error.to_string()))?
    }

    fn prepare(&self) -> Result<Prepared, OpenError> {
        match self.0.destination() {
            Destination::Url(url) => Ok(Prepared::Url(url.as_str().to_owned())),
            Destination::Path(path) => Ok(Prepared::Path(descriptor(path)?)),
            Destination::Reveal(path) => {
                let file = descriptor(path)?;
                let uri = url::Url::from_file_path(path)
                    .map_err(|()| OpenError::InvalidPath)?
                    .into();
                Ok(Prepared::Reveal { file, uri })
            }
        }
    }

    pub fn describe(&self) -> String {
        match self.0.destination() {
            Destination::Url(url) => url.as_str().to_owned(),
            Destination::Path(path) | Destination::Reveal(path) => path.display().to_string(),
        }
    }

    pub fn dispatch(
        &self,
        bus: &Bus,
        origin: &Origin,
        completion: impl FnOnce(Result<(), OpenError>) + Send + 'static,
    ) -> Result<(), OpenError> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static PENDING: AtomicUsize = AtomicUsize::new(0);
        let prepared = self.prepare()?;
        #[allow(deprecated)]
        PENDING
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < 256).then_some(n + 1)
            })
            .map_err(|_| OpenError::Desktop("too many pending desktop requests".into()))?;
        let bus = bus.clone();
        let origin = origin.clone();
        spawn(async move {
            let answers = answers(&bus).await;
            let result = execute_async(&bus, prepared, &origin).await;
            PENDING.fetch_sub(1, Ordering::Relaxed);
            completion(match (result, answers) {
                (Ok(Accepted::Asked(request)), Ok(answers)) => answer(answers, &request).await,
                (Ok(Accepted::Asked(_)), Err(error)) => {
                    eprintln!("aqua: cannot hear whether the desktop opened the target: {error}");
                    Ok(())
                }
                (Ok(Accepted::Shown), _) => Ok(()),
                (Err(error), _) => Err(error),
            });
        });
        Ok(())
    }
}

enum Accepted {
    Asked(OwnedObjectPath),
    Shown,
}

async fn answers(bus: &Bus) -> Result<SignalStream, PortalError> {
    let connection = bus.connection().await?;
    let subscribe = |error: zbus::Error| PortalError::Subscribe {
        interface: REQUEST,
        member: RESPONSE,
        reason: error.to_string(),
    };
    let rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .interface(REQUEST)
        .and_then(|rule| rule.member(RESPONSE))
        .map_err(subscribe)?
        .build();
    let stream = MessageStream::for_match_rule(rule, &connection, None)
        .await
        .map_err(subscribe)?;
    Ok(Box::pin(stream))
}

async fn answer(mut answers: SignalStream, request: &OwnedObjectPath) -> Result<(), OpenError> {
    let response = async {
        while let Some(message) = answers.next().await {
            let Ok(message) = message else {
                continue;
            };
            let ours = message
                .header()
                .path()
                .is_some_and(|path| path.as_str() == request.as_str());
            if !ours {
                continue;
            }
            let body = message.body();
            let (code, _) = body
                .deserialize::<(u32, HashMap<String, OwnedValue>)>()
                .map_err(|error| OpenError::Desktop(error.to_string()))?;
            return match code {
                0 | 1 => Ok(()),
                _ => Err(OpenError::Desktop(
                    "the desktop accepted the request but could not open the target".into(),
                )),
            };
        }
        Ok(())
    };
    future::or(response, async {
        async_io::Timer::after(ANSWER_LIMIT).await;
        Ok(())
    })
    .await
}

async fn execute_async(
    bus: &Bus,
    prepared: Prepared,
    origin: &Origin,
) -> Result<Accepted, OpenError> {
    let options = origin.options();
    let parent = origin.parent.as_str();
    let opened = match prepared {
        Prepared::Url(url) => {
            bus.call_async::<_, OwnedObjectPath>(
                OPEN_URI,
                &(parent, url.as_str(), &options),
                CALL_TIMEOUT,
            )
            .await
        }
        Prepared::Path(file) => {
            bus.call_async::<_, OwnedObjectPath>(
                OPEN_FILE,
                &(parent, Fd::from(&file), &options),
                CALL_TIMEOUT,
            )
            .await
        }
        Prepared::Reveal { file, uri } => {
            return match bus
                .call_async::<_, OwnedObjectPath>(
                    OPEN_DIRECTORY,
                    &(parent, Fd::from(&file), &options),
                    CALL_TIMEOUT,
                )
                .await
            {
                Ok(request) => Ok(Accepted::Asked(request)),
                Err(PortalError::Missing { .. }) => show_items(bus, &uri, origin)
                    .await
                    .map(|()| Accepted::Shown),
                Err(error) => Err(desktop_error(error)),
            };
        }
    };
    match opened {
        Ok(request) => Ok(Accepted::Asked(request)),
        Err(PortalError::Missing { .. }) => Err(OpenError::Unsupported(
            "the session bus has no org.freedesktop.portal.OpenURI",
        )),
        Err(error) => Err(desktop_error(error)),
    }
}

async fn show_items(bus: &Bus, uri: &str, origin: &Origin) -> Result<(), OpenError> {
    let startup = origin.activation_token.as_deref().unwrap_or_default();
    match bus
        .call_async::<_, ()>(SHOW_ITEMS, &(vec![uri], startup), CALL_TIMEOUT)
        .await
    {
        Ok(()) => Ok(()),
        Err(PortalError::Missing { .. }) => Err(OpenError::Unsupported(
            "the session bus has neither the OpenURI portal nor org.freedesktop.FileManager1",
        )),
        Err(error) => Err(desktop_error(error)),
    }
}
