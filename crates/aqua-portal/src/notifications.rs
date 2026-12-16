pub mod activation;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures_lite::{future, StreamExt};
use zbus::message::Message;
use zbus::zvariant::{OwnedValue, Value};

use crate::bus::{spawn, Listener, Signal};
use crate::{Bus, Method, PortalError};

pub use aqua_shell::notifications::{
    native_tag, AppIdentity, Notification, NotificationAction, NotificationError,
    NotificationResponse, ResponseHandler,
};

const CALL_TIMEOUT: Duration = Duration::from_secs(3);
const ACTIVE_LIMIT: usize = 256;
const ACTIVATE: &str = "default";
const ACTION_PREFIX: &str = "action:";

const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const PORTAL_INTERFACE: &str = "org.freedesktop.portal.Notification";
const FREEDESKTOP_PATH: &str = "/org/freedesktop/Notifications";
const FREEDESKTOP_INTERFACE: &str = "org.freedesktop.Notifications";

const fn portal(member: &'static str) -> Method {
    Method {
        service: "org.freedesktop.portal.Desktop",
        path: PORTAL_PATH,
        interface: PORTAL_INTERFACE,
        member,
    }
}

const fn freedesktop(member: &'static str) -> Method {
    Method {
        service: "org.freedesktop.Notifications",
        path: FREEDESKTOP_PATH,
        interface: FREEDESKTOP_INTERFACE,
        member,
    }
}

const ADD: Method = portal("AddNotification");
const REMOVE: Method = portal("RemoveNotification");
const NOTIFY: Method = freedesktop("Notify");
const CLOSE: Method = freedesktop("CloseNotification");
const CAPABILITIES: Method = freedesktop("GetCapabilities");

const SIGNALS: &[Signal] = &[
    Signal {
        path: PORTAL_PATH,
        interface: PORTAL_INTERFACE,
        member: "ActionInvoked",
    },
    Signal {
        path: FREEDESKTOP_PATH,
        interface: FREEDESKTOP_INTERFACE,
        member: "ActionInvoked",
    },
    Signal {
        path: FREEDESKTOP_PATH,
        interface: FREEDESKTOP_INTERFACE,
        member: "NotificationClosed",
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Portal,
    Freedesktop,
}

impl Route {
    pub fn for_this_process() -> Route {
        let sandboxed =
            std::path::Path::new("/.flatpak-info").exists() || std::env::var_os("SNAP").is_some();
        match sandboxed {
            true => Route::Portal,
            false => Route::Freedesktop,
        }
    }

    fn other(self) -> Route {
        match self {
            Route::Portal => Route::Freedesktop,
            Route::Freedesktop => Route::Portal,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Routing {
    Untried { first: Route },
    Settled(Route),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Shown {
    Portal(String),
    Freedesktop(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Entry {
    Pending(usize),
    Shown(Shown),
}

type Active = Arc<Mutex<HashMap<String, Entry>>>;

fn lock(active: &Mutex<HashMap<String, Entry>>) -> MutexGuard<'_, HashMap<String, Entry>> {
    active.lock().unwrap_or_else(|error| error.into_inner())
}

fn lock_routing(routing: &Mutex<Routing>) -> MutexGuard<'_, Routing> {
    routing.lock().unwrap_or_else(|error| error.into_inner())
}

fn action_key(id: &str) -> String {
    format!("{ACTION_PREFIX}{id}")
}

fn response(tag: String, key: &str) -> Option<NotificationResponse> {
    match key {
        ACTIVATE => Some(NotificationResponse {
            tag,
            action_id: None,
        }),
        key => key
            .strip_prefix(ACTION_PREFIX)
            .map(|action| NotificationResponse {
                tag,
                action_id: Some(action.to_owned()),
            }),
    }
}

fn escape_markup(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn native_error(error: PortalError) -> NotificationError {
    match error {
        PortalError::Missing { .. } => NotificationError::Unsupported,
        error => NotificationError::Native(error.to_string()),
    }
}

fn claim(active: &Active, shown: &Shown) -> Option<String> {
    let mut active = lock(active);
    let tag = active
        .iter()
        .find(|(_, current)| matches!(current, Entry::Shown(current) if current == shown))
        .map(|(tag, _)| tag.clone())?;
    active.remove(&tag);
    Some(tag)
}

fn release_pending(active: &Active, tag: &str) {
    let mut active = lock(active);
    let remove = match active.get_mut(tag) {
        Some(Entry::Pending(count)) if *count > 1 => {
            *count -= 1;
            false
        }
        Some(Entry::Pending(_)) => true,
        _ => false,
    };
    if remove {
        active.remove(tag);
    }
}

fn dispatch(active: &Active, respond: &ResponseHandler, message: &Message) {
    let header = message.header();
    let interface = header.interface().map(|name| name.as_str().to_owned());
    let member = header.member().map(|name| name.as_str().to_owned());
    let body = message.body();
    let answer = match (interface.as_deref(), member.as_deref()) {
        (Some(PORTAL_INTERFACE), Some("ActionInvoked")) => body
            .deserialize::<(String, String, Vec<OwnedValue>)>()
            .ok()
            .and_then(|(id, key, _)| {
                claim(active, &Shown::Portal(id)).and_then(|tag| response(tag, &key))
            }),
        (Some(FREEDESKTOP_INTERFACE), Some("ActionInvoked")) => body
            .deserialize::<(u32, String)>()
            .ok()
            .and_then(|(id, key)| {
                claim(active, &Shown::Freedesktop(id)).and_then(|tag| response(tag, &key))
            }),
        (Some(FREEDESKTOP_INTERFACE), Some("NotificationClosed")) => {
            if let Ok((id, _)) = body.deserialize::<(u32, u32)>() {
                claim(active, &Shown::Freedesktop(id));
            }
            None
        }
        _ => None,
    };
    if let Some(answer) = answer {
        respond(answer);
    }
}

enum Command {
    Signal(Message),
    Show(Notification),
    Withdraw(String),
    Flush(std::sync::mpsc::Sender<Result<(), NotificationError>>),
}

pub struct NotificationCenter {
    routing: Arc<Mutex<Routing>>,
    active: Active,
    commands: async_channel::Sender<Command>,
    _listener: Listener,
}

impl NotificationCenter {
    pub fn new(
        identity: AppIdentity,
        response: ResponseHandler,
    ) -> Result<Self, NotificationError> {
        let bus = Bus::session().map_err(native_error)?;
        Self::on(bus, identity, response, Route::for_this_process())
    }

    pub fn on(
        bus: Bus,
        identity: AppIdentity,
        response: ResponseHandler,
        first: Route,
    ) -> Result<Self, NotificationError> {
        let active: Active = Arc::new(Mutex::new(HashMap::new()));
        let routing = Arc::new(Mutex::new(Routing::Untried { first }));
        let (commands, queue) = async_channel::bounded(ACTIVE_LIMIT * 2);
        let (listener, stopped) = Listener::channel();

        let worker_active = active.clone();
        let worker_routing = routing.clone();
        spawn(async move {
            run_center(
                bus,
                identity,
                response,
                worker_active,
                worker_routing,
                queue,
                stopped,
            )
            .await;
        });

        Ok(Self {
            routing,
            active,
            commands,
            _listener: listener,
        })
    }

    pub fn route(&self) -> Option<Route> {
        match *lock_routing(&self.routing) {
            Routing::Untried { .. } => None,
            Routing::Settled(route) => Some(route),
        }
    }

    pub fn show(&mut self, notification: Notification) -> Result<(), NotificationError> {
        notification.validate()?;
        {
            let mut active = lock(&self.active);
            if active.len() >= ACTIVE_LIMIT && !active.contains_key(&notification.tag) {
                return Err(NotificationError::TooManyActive);
            }
            match active.get_mut(&notification.tag) {
                Some(Entry::Pending(count)) => *count += 1,
                Some(Entry::Shown(_)) => {}
                None => {
                    active.insert(notification.tag.clone(), Entry::Pending(1));
                }
            }
        }
        self.commands
            .try_send(Command::Show(notification))
            .map_err(|error| {
                let message = error.to_string();
                if let Command::Show(notification) = error.into_inner() {
                    release_pending(&self.active, &notification.tag);
                }
                NotificationError::Native(message)
            })
    }

    pub fn withdraw(&mut self, tag: &str) -> Result<(), NotificationError> {
        self.commands
            .try_send(Command::Withdraw(tag.to_owned()))
            .map_err(|error| NotificationError::Native(error.to_string()))
    }

    pub fn flush(&self, timeout: Duration) -> Result<(), NotificationError> {
        let (sender, receiver) = std::sync::mpsc::channel();
        self.commands
            .try_send(Command::Flush(sender))
            .map_err(|error| NotificationError::Native(error.to_string()))?;
        receiver
            .recv_timeout(timeout)
            .map_err(|error| NotificationError::Native(error.to_string()))?
    }
}

struct CenterWorker {
    app: AppIdentity,
    bus: Bus,
    routing: Arc<Mutex<Routing>>,
    markup: Option<bool>,
    active: Active,
}

async fn run_center(
    bus: Bus,
    app: AppIdentity,
    response: ResponseHandler,
    active: Active,
    routing: Arc<Mutex<Routing>>,
    queue: async_channel::Receiver<Command>,
    stopped: async_channel::Receiver<()>,
) {
    let mut signals = None;
    if let Some(Ok(connection)) = future::or(async { Some(bus.connection().await) }, async {
        let _ = stopped.recv().await;
        None
    })
    .await
    {
        match future::or(
            async { Some(Bus::subscribe(&connection, SIGNALS).await) },
            async {
                let _ = stopped.recv().await;
                None
            },
        )
        .await
        {
            Some(Ok(stream)) => signals = Some(stream),
            Some(Err(error)) => {
                eprintln!("aqua: notification actions are not followed: {error}");
            }
            None => return,
        }
    } else if stopped.is_closed() {
        return;
    }

    let mut worker = CenterWorker {
        app,
        bus,
        routing,
        markup: None,
        active,
    };
    let mut last_result: Result<(), NotificationError> = Ok(());

    loop {
        let next = async {
            if let Some(stream) = signals.as_mut() {
                match stream.next().await {
                    Some(Ok(message)) => return Some(Command::Signal(message)),
                    Some(Err(_)) | None => signals = None,
                }
            }
            future::pending().await
        };
        let Some(command) = future::or(
            async {
                let _ = stopped.recv().await;
                None
            },
            future::or(next, async { queue.recv().await.ok() }),
        )
        .await
        else {
            break;
        };
        if signals.is_none()
            && let Ok(connection) = worker.bus.connection().await
            && let Ok(stream) = Bus::subscribe(&connection, SIGNALS).await
        {
            signals = Some(stream);
        }
        match command {
            Command::Signal(message) => dispatch(&worker.active, &response, &message),
            Command::Show(notification) => {
                let result = worker.show(notification).await;
                if let Err(error) = &result {
                    eprintln!("aqua: notification delivery failed: {error}");
                }
                if last_result.is_ok() {
                    last_result = result;
                }
            }
            Command::Withdraw(tag) => {
                let result = worker.withdraw(&tag).await;
                if let Err(error) = &result {
                    eprintln!("aqua: notification withdraw failed: {error}");
                }
                if last_result.is_ok() {
                    last_result = result;
                }
            }
            Command::Flush(sender) => {
                let _ = sender.send(std::mem::replace(&mut last_result, Ok(())));
            }
        }
    }
}

impl CenterWorker {
    async fn show(&mut self, notification: Notification) -> Result<(), NotificationError> {
        let previous = match lock(&self.active).get(&notification.tag) {
            Some(Entry::Shown(shown)) => Some(shown.clone()),
            _ => None,
        };
        let routes = match *lock_routing(&self.routing) {
            Routing::Untried { first } => vec![first, first.other()],
            Routing::Settled(route) => vec![route],
        };
        let mut failure = None;
        for route in routes {
            let shown = match route {
                Route::Portal => self.show_portal(&notification).await,
                Route::Freedesktop => {
                    self.show_freedesktop(&notification, previous.as_ref())
                        .await
                }
            };
            match shown {
                Ok(shown) => {
                    *lock_routing(&self.routing) = Routing::Settled(route);
                    lock(&self.active).insert(notification.tag, Entry::Shown(shown));
                    return Ok(());
                }
                Err(error) => failure = Some(error),
            }
        }
        release_pending(&self.active, &notification.tag);
        Err(native_error(failure.unwrap_or_else(|| {
            panic!("aqua: a notification was shown through no route")
        })))
    }

    async fn show_portal(&self, notification: &Notification) -> Result<Shown, PortalError> {
        let id = notification.native_tag();
        let buttons: Vec<HashMap<&str, Value<'_>>> = notification
            .actions
            .iter()
            .map(|action| {
                HashMap::from([
                    ("label", Value::from(action.label.as_str())),
                    ("action", Value::from(action_key(&action.id))),
                ])
            })
            .collect();
        let mut content: HashMap<&str, Value<'_>> = HashMap::from([
            ("title", Value::from(notification.title.as_str())),
            ("body", Value::from(notification.body.as_str())),
            ("default-action", Value::from(ACTIVATE)),
        ]);
        if !buttons.is_empty() {
            content.insert("buttons", Value::from(buttons));
        }
        self.bus
            .call_async::<_, ()>(ADD, &(id.as_str(), content), CALL_TIMEOUT)
            .await?;
        Ok(Shown::Portal(id))
    }

    async fn markup(&mut self) -> bool {
        if let Some(markup) = self.markup {
            return markup;
        }
        let markup = self
            .bus
            .call_async::<_, Vec<String>>(CAPABILITIES, &(), CALL_TIMEOUT)
            .await
            .is_ok_and(|capabilities| capabilities.iter().any(|name| name == "body-markup"));
        self.markup = Some(markup);
        markup
    }

    async fn show_freedesktop(
        &mut self,
        notification: &Notification,
        previous: Option<&Shown>,
    ) -> Result<Shown, PortalError> {
        let replaces = match previous {
            Some(Shown::Freedesktop(id)) => *id,
            _ => 0,
        };
        let body = match self.markup().await {
            true => escape_markup(&notification.body),
            false => notification.body.clone(),
        };
        let actions: Vec<String> = std::iter::once([ACTIVATE.to_owned(), "Open".to_owned()])
            .chain(
                notification
                    .actions
                    .iter()
                    .map(|action| [action_key(&action.id), action.label.clone()]),
            )
            .flatten()
            .collect();
        let hints: HashMap<&str, Value<'_>> =
            HashMap::from([("desktop-entry", Value::from(self.app.identifier()))]);
        let id = self
            .bus
            .call_async::<_, u32>(
                NOTIFY,
                &(
                    self.app.name(),
                    replaces,
                    "",
                    notification.title.as_str(),
                    body.as_str(),
                    actions,
                    hints,
                    -1i32,
                ),
                CALL_TIMEOUT,
            )
            .await?;
        Ok(Shown::Freedesktop(id))
    }

    async fn withdraw(&mut self, tag: &str) -> Result<(), NotificationError> {
        let shown = match lock(&self.active).remove(tag) {
            Some(Entry::Shown(shown)) => Some(shown),
            _ => None,
        };
        let routing = *lock_routing(&self.routing);
        let withdrawn = match (shown, routing) {
            (Some(Shown::Portal(id)), _) => {
                self.bus
                    .call_async::<_, ()>(REMOVE, &(id.as_str(),), CALL_TIMEOUT)
                    .await
            }
            (None, Routing::Settled(Route::Portal)) => {
                self.bus
                    .call_async::<_, ()>(REMOVE, &(native_tag(tag).as_str(),), CALL_TIMEOUT)
                    .await
            }
            (Some(Shown::Freedesktop(id)), _) => {
                self.bus
                    .call_async::<_, ()>(CLOSE, &(id,), CALL_TIMEOUT)
                    .await
            }
            (None, _) => Ok(()),
        };
        match withdrawn {
            Ok(()) | Err(PortalError::Missing { .. }) => Ok(()),
            Err(error) => Err(NotificationError::Native(error.to_string())),
        }
    }
}
