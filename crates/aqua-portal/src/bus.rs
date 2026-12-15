use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::Poll;
use std::time::Duration;

use futures_lite::{future, Stream, StreamExt};
use zbus::message::{Message, Type as MessageType};
use zbus::zvariant::DynamicType;
use zbus::{Connection, MatchRule, MessageStream};

pub type Wake = Arc<dyn Fn() + Send + Sync>;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const EMIT_TIMEOUT: Duration = Duration::from_secs(3);
const SUBSCRIBE_TIMEOUT: Duration = Duration::from_secs(3);

type Task = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;
pub(crate) type SignalStream = Pin<Box<dyn Stream<Item = zbus::Result<Message>> + Send>>;

struct Worker {
    sender: async_channel::Sender<Task>,
}

static WORKER: OnceLock<Worker> = OnceLock::new();

fn worker() -> &'static Worker {
    WORKER.get_or_init(|| {
        let (sender, receiver) = async_channel::unbounded::<Task>();
        std::thread::Builder::new()
            .name("aqua-portal-worker".into())
            .spawn(move || drive(receiver))
            .unwrap_or_else(|error| panic!("aqua: cannot start the portal worker: {error}"));
        Worker { sender }
    })
}

fn drive(receiver: async_channel::Receiver<Task>) {
    let mut tasks: Vec<Task> = Vec::new();
    let mut incoming = Box::pin(receiver.recv());
    let mut closed = false;
    zbus::block_on(future::poll_fn(|cx| {
        while !closed {
            match incoming.as_mut().poll(cx) {
                Poll::Ready(Ok(task)) => {
                    tasks.push(task);
                    incoming = Box::pin(receiver.recv());
                }
                Poll::Ready(Err(_)) => {
                    closed = true;
                }
                Poll::Pending => break,
            }
        }
        let mut index = 0;
        while index < tasks.len() {
            match tasks[index].as_mut().poll(cx) {
                Poll::Ready(()) => {
                    drop(tasks.swap_remove(index));
                }
                Poll::Pending => {
                    index += 1;
                }
            }
        }
        if closed && tasks.is_empty() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }));
}

pub(crate) fn spawn(task: impl Future<Output = ()> + Send + 'static) {
    let _ = worker().sender.try_send(Box::pin(task));
}

async fn join_all<F, T>(futures: Vec<F>) -> Vec<T>
where
    F: Future<Output = T>,
{
    let mut pending: Vec<Option<Pin<Box<F>>>> =
        futures.into_iter().map(|f| Some(Box::pin(f))).collect();
    let mut results: Vec<Option<T>> = (0..pending.len()).map(|_| None).collect();
    future::poll_fn(|cx| {
        let mut all_done = true;
        for (slot, output) in pending.iter_mut().zip(results.iter_mut()) {
            if let Some(fut) = slot.as_mut() {
                match fut.as_mut().poll(cx) {
                    Poll::Ready(value) => {
                        *output = Some(value);
                        *slot = None;
                    }
                    Poll::Pending => {
                        all_done = false;
                    }
                }
            }
        }
        if all_done {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
    results
        .into_iter()
        .map(|item| item.expect("invariant: all futures completed"))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Method {
    pub service: &'static str,
    pub path: &'static str,
    pub interface: &'static str,
    pub member: &'static str,
}

impl std::fmt::Display for Method {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{} on {}", self.interface, self.member, self.service)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PortalError {
    #[error("cannot connect to the D-Bus {bus}: {reason}")]
    Connect { bus: String, reason: String },
    #[error("{method} is not available: {reason}")]
    Missing { method: Method, reason: String },
    #[error("{method} failed: {reason}")]
    Failed { method: Method, reason: String },
    #[error("{method} did not answer within {after:?}")]
    Timeout { method: Method, after: Duration },
    #[error("{method} answered with an unexpected body: {reason}")]
    Reply { method: Method, reason: String },
    #[error("cannot subscribe to {interface}.{member}: {reason}")]
    Subscribe {
        interface: &'static str,
        member: &'static str,
        reason: String,
    },
    #[error("cannot emit {interface}.{member} at {path}: {reason}")]
    Emit {
        path: String,
        interface: &'static str,
        member: &'static str,
        reason: String,
    },
}

const MISSING_ERRORS: &[&str] = &[
    "org.freedesktop.DBus.Error.ServiceUnknown",
    "org.freedesktop.DBus.Error.NameHasNoOwner",
    "org.freedesktop.DBus.Error.UnknownMethod",
    "org.freedesktop.DBus.Error.UnknownInterface",
    "org.freedesktop.DBus.Error.UnknownObject",
];

fn call_error(method: Method, error: zbus::Error) -> PortalError {
    let name = match &error {
        zbus::Error::MethodError(name, _, _) => Some(name.as_str().to_owned()),
        zbus::Error::FDO(error) => Some(zbus::DBusError::name(error.as_ref()).as_str().to_owned()),
        _ => None,
    };
    let reason = error.to_string();
    match name {
        Some(name) if MISSING_ERRORS.contains(&name.as_str()) => {
            PortalError::Missing { method, reason }
        }
        _ => PortalError::Failed { method, reason },
    }
}

pub(crate) struct Signal {
    pub path: &'static str,
    pub interface: &'static str,
    pub member: &'static str,
}

#[derive(Clone, Debug)]
enum Target {
    Session,
    Address(String),
}

impl Target {
    fn label(&self) -> String {
        match self {
            Target::Session => "session bus".to_owned(),
            Target::Address(address) => format!("bus at {address}"),
        }
    }
}

enum ConnectionState {
    Idle,
    Connecting {
        waiters: Vec<async_channel::Sender<Result<Connection, PortalError>>>,
    },
    Connected(Connection),
}

struct Endpoint {
    target: Target,
    state: Mutex<ConnectionState>,
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint")
            .field("target", &self.target)
            .finish()
    }
}

impl Endpoint {
    fn new(target: Target) -> Arc<Self> {
        Arc::new(Self {
            target,
            state: Mutex::new(ConnectionState::Idle),
        })
    }

    async fn connect(self: &Arc<Self>) -> Result<Connection, PortalError> {
        let receiver = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            match &mut *state {
                ConnectionState::Connected(connection) => return Ok(connection.clone()),
                ConnectionState::Connecting { waiters } => {
                    let (sender, receiver) = async_channel::bounded(1);
                    waiters.push(sender);
                    receiver
                }
                ConnectionState::Idle => {
                    let (sender, receiver) = async_channel::bounded(1);
                    *state = ConnectionState::Connecting {
                        waiters: vec![sender],
                    };
                    let endpoint = self.clone();
                    spawn(async move {
                        endpoint.establish().await;
                    });
                    receiver
                }
            }
        };
        receiver.recv().await.unwrap_or_else(|_| {
            Err(PortalError::Connect {
                bus: self.target.label(),
                reason: "portal worker stopped".to_owned(),
            })
        })
    }

    async fn establish(&self) {
        let label = self.target.label();
        let built = match &self.target {
            Target::Session => build_connection(&label, zbus::connection::Builder::session()).await,
            Target::Address(address) => {
                build_connection(&label, zbus::connection::Builder::address(address.as_str())).await
            }
        };
        let waiters = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let next = match &built {
                Ok(connection) => ConnectionState::Connected(connection.clone()),
                Err(_) => ConnectionState::Idle,
            };
            match std::mem::replace(&mut *state, next) {
                ConnectionState::Connecting { waiters } => waiters,
                _ => Vec::new(),
            }
        };
        for waiter in waiters {
            let _ = waiter.try_send(built.clone());
        }
    }

    fn unique_name(&self) -> Option<String> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        match &*state {
            ConnectionState::Connected(connection) => connection
                .unique_name()
                .map(|name| name.as_str().to_owned()),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Bus {
    endpoint: Arc<Endpoint>,
}

static SESSION: OnceLock<Arc<Endpoint>> = OnceLock::new();

fn connect_error(bus: &str) -> impl Fn(zbus::Error) -> PortalError + '_ {
    move |error| PortalError::Connect {
        bus: bus.to_owned(),
        reason: error.to_string(),
    }
}

async fn bounded<T>(
    work: impl Future<Output = Result<T, PortalError>>,
    after: Duration,
    expired: impl FnOnce() -> PortalError,
) -> Result<T, PortalError> {
    future::or(work, async {
        async_io::Timer::after(after).await;
        Err(expired())
    })
    .await
}

async fn build_connection(
    label: &str,
    builder: zbus::Result<zbus::connection::Builder<'_>>,
) -> Result<Connection, PortalError> {
    let builder = builder.map_err(connect_error(label))?;
    bounded(
        async { builder.build().await.map_err(connect_error(label)) },
        CONNECT_TIMEOUT,
        || PortalError::Connect {
            bus: label.to_owned(),
            reason: format!("no answer within {CONNECT_TIMEOUT:?}"),
        },
    )
    .await
}

impl Bus {
    pub fn session() -> Result<Bus, PortalError> {
        let endpoint = SESSION
            .get_or_init(|| Endpoint::new(Target::Session))
            .clone();
        Ok(Bus { endpoint })
    }

    pub fn connect(address: &str) -> Result<Bus, PortalError> {
        Ok(Bus {
            endpoint: Endpoint::new(Target::Address(address.to_owned())),
        })
    }

    pub fn unique_name(&self) -> Option<String> {
        self.endpoint.unique_name()
    }

    pub(crate) async fn connection(&self) -> Result<Connection, PortalError> {
        self.endpoint.connect().await
    }

    pub(crate) async fn call_on<B, R>(
        connection: &Connection,
        method: Method,
        body: &B,
        timeout: Duration,
    ) -> Result<R, PortalError>
    where
        B: serde::Serialize + DynamicType,
        R: for<'d> serde::Deserialize<'d> + zbus::zvariant::Type,
    {
        bounded(
            async {
                let reply = connection
                    .call_method(
                        Some(method.service),
                        method.path,
                        Some(method.interface),
                        method.member,
                        body,
                    )
                    .await
                    .map_err(|error| call_error(method, error))?;
                reply
                    .body()
                    .deserialize::<R>()
                    .map_err(|error| PortalError::Reply {
                        method,
                        reason: error.to_string(),
                    })
            },
            timeout,
            || PortalError::Timeout {
                method,
                after: timeout,
            },
        )
        .await
    }

    pub(crate) async fn call_async<B, R>(
        &self,
        method: Method,
        body: &B,
        timeout: Duration,
    ) -> Result<R, PortalError>
    where
        B: serde::Serialize + DynamicType,
        R: for<'d> serde::Deserialize<'d> + zbus::zvariant::Type,
    {
        let connection = self.connection().await?;
        Self::call_on(&connection, method, body, timeout).await
    }

    pub(crate) async fn emit_async<B>(
        &self,
        path: &str,
        interface: &'static str,
        member: &'static str,
        body: &B,
    ) -> Result<(), PortalError>
    where
        B: serde::Serialize + DynamicType,
    {
        let connection = self.connection().await?;
        bounded(
            async {
                connection
                    .emit_signal(None::<()>, path, interface, member, body)
                    .await
                    .map_err(|error| PortalError::Emit {
                        path: path.to_owned(),
                        interface,
                        member,
                        reason: error.to_string(),
                    })
            },
            EMIT_TIMEOUT,
            || PortalError::Emit {
                path: path.to_owned(),
                interface,
                member,
                reason: format!("no answer within {EMIT_TIMEOUT:?}"),
            },
        )
        .await
    }

    pub(crate) async fn subscribe(
        connection: &Connection,
        signals: &'static [Signal],
    ) -> Result<SignalStream, PortalError> {
        let results = join_all(
            signals
                .iter()
                .map(|signal| subscribe_one(connection, signal))
                .collect(),
        )
        .await;
        let mut merged: Option<SignalStream> = None;
        for result in results {
            let stream = result?;
            merged = Some(match merged {
                None => Box::pin(stream),
                Some(previous) => Box::pin(previous.or(stream)),
            });
        }
        Ok(merged.unwrap_or_else(|| Box::pin(futures_lite::stream::pending())))
    }
}

async fn subscribe_one(
    connection: &Connection,
    signal: &'static Signal,
) -> Result<MessageStream, PortalError> {
    let subscribe_error = |error: zbus::Error| PortalError::Subscribe {
        interface: signal.interface,
        member: signal.member,
        reason: error.to_string(),
    };
    let rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .path(signal.path)
        .and_then(|rule| rule.interface(signal.interface))
        .and_then(|rule| rule.member(signal.member))
        .map_err(subscribe_error)?
        .build();
    bounded(
        async {
            MessageStream::for_match_rule(rule, connection, None)
                .await
                .map_err(subscribe_error)
        },
        SUBSCRIBE_TIMEOUT,
        || PortalError::Subscribe {
            interface: signal.interface,
            member: signal.member,
            reason: format!("no answer within {SUBSCRIBE_TIMEOUT:?}"),
        },
    )
    .await
}

pub(crate) struct Listener {
    stop: Option<async_channel::Sender<()>>,
}

impl Listener {
    pub(crate) fn channel() -> (Self, async_channel::Receiver<()>) {
        let (stop, stopped) = async_channel::bounded::<()>(1);
        (Self { stop: Some(stop) }, stopped)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        drop(self.stop.take());
    }
}

pub(crate) fn spawn_stream(
    mut stream: SignalStream,
    stopped: async_channel::Receiver<()>,
    mut handle: impl FnMut(&Message) + Send + 'static,
) {
    spawn(async move {
        future::or(
            async move {
                while let Some(message) = stream.next().await {
                    if let Ok(message) = message {
                        handle(&message);
                    }
                }
            },
            async move {
                let _ = stopped.recv().await;
            },
        )
        .await;
    });
}
