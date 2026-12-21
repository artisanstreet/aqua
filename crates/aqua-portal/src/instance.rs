use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use aqua_shell::AppId;
use futures_lite::future;
use zbus::fdo::{self, RequestNameFlags, RequestNameReply};
use zbus::zvariant::{OwnedValue, Value};
use zbus::Connection;

use crate::{Bus, PortalError};

const CLAIM_LIMIT: Duration = Duration::from_secs(10);
const INSTANCE: &str = "com.artisanstreet.Aqua.Instance1";
const TOKEN: &str = "activation-token";
const MAX_LAUNCH_BYTES: usize = 2 * 1024 * 1024;

pub type OnLaunch = Arc<dyn Fn(SecondLaunch) -> Result<(), DeliveryError> + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DeliveryError {
    #[error("the application has too many pending launches")]
    Busy,
    #[error("the application has stopped accepting launches")]
    Closed,
}

impl From<DeliveryError> for fdo::Error {
    fn from(error: DeliveryError) -> Self {
        match error {
            DeliveryError::Busy => Self::LimitsExceeded(error.to_string()),
            DeliveryError::Closed => Self::Failed(error.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecondLaunch {
    working_directory: PathBuf,
    arguments: Vec<OsString>,
    activation_token: Option<String>,
}

impl SecondLaunch {
    pub fn new(
        working_directory: PathBuf,
        arguments: impl IntoIterator<Item = OsString>,
        activation_token: Option<String>,
    ) -> SecondLaunch {
        SecondLaunch {
            working_directory,
            arguments: arguments.into_iter().collect(),
            activation_token: activation_token.filter(|token| !token.is_empty()),
        }
    }

    pub fn working_directory(&self) -> PathBuf {
        self.working_directory.clone()
    }

    pub fn arguments(&self) -> Vec<OsString> {
        self.arguments.clone()
    }

    pub fn activation_token(&self) -> Option<&str> {
        self.activation_token.as_deref()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ClaimError {
    #[error("no session bus to claim {app_id} on")]
    Bus {
        app_id: AppId,
        #[source]
        source: PortalError,
    },
    #[error("claiming the bus name {app_id} failed")]
    Name {
        app_id: AppId,
        #[source]
        source: Box<zbus::Error>,
    },
    #[error("the working directory of this launch of {app_id} is unknown")]
    WorkingDirectory {
        app_id: AppId,
        #[source]
        source: std::io::Error,
    },
    #[error("the running {app_id} did not accept this launch")]
    Rejected {
        app_id: AppId,
        #[source]
        source: Box<zbus::Error>,
    },
    #[error("claiming {app_id} took longer than {after:?}")]
    Timeout { app_id: AppId, after: Duration },
}

#[derive(Debug)]
pub enum Claim {
    First(FirstInstance),
    Done,
}

pub struct FirstInstance {
    connection: Connection,
    app_id: AppId,
}

impl std::fmt::Debug for FirstInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FirstInstance")
            .field("app_id", &self.app_id)
            .finish_non_exhaustive()
    }
}

impl Drop for FirstInstance {
    fn drop(&mut self) {
        let released = zbus::block_on(future::or(
            self.connection.release_name(self.app_id.as_str()),
            async {
                async_io::Timer::after(CLAIM_LIMIT).await;
                Err(zbus::Error::Failure("the bus did not answer".into()))
            },
        ));
        if let Err(error) = released {
            eprintln!("aqua: releasing {} failed: {error}", self.app_id);
        }
    }
}

struct Launches(OnLaunch);

struct Desktop(OnLaunch);

fn deliver(
    handler: &OnLaunch,
    working_directory: PathBuf,
    arguments: impl IntoIterator<Item = OsString>,
    mut platform: HashMap<String, OwnedValue>,
) -> fdo::Result<()> {
    let token = platform
        .remove(TOKEN)
        .map(String::try_from)
        .transpose()
        .map_err(|error| fdo::Error::InvalidArgs(format!("invalid activation token: {error}")))?;
    let launch = SecondLaunch::new(working_directory, arguments, token);
    let directory = launch.working_directory.as_os_str().as_bytes();
    if !launch.working_directory.is_absolute() || directory.contains(&0) {
        return Err(fdo::Error::InvalidArgs("invalid working directory".into()));
    }
    let mut bytes = directory.len() + launch.activation_token().map_or(0, str::len);
    for argument in &launch.arguments {
        if argument.as_bytes().contains(&0) {
            return Err(fdo::Error::InvalidArgs(
                "argument contains a null byte".into(),
            ));
        }
        bytes += argument.len() + std::mem::size_of::<OsString>();
    }
    if bytes > MAX_LAUNCH_BYTES {
        return Err(fdo::Error::LimitsExceeded("launch is too large".into()));
    }
    handler(launch).map_err(fdo::Error::from)
}

#[zbus::interface(name = "org.freedesktop.Application", spawn = false)]
impl Desktop {
    fn activate(&self, platform_data: HashMap<String, OwnedValue>) -> fdo::Result<()> {
        deliver(&self.0, PathBuf::from("/"), [], platform_data)
    }

    fn open(
        &self,
        uris: Vec<String>,
        platform_data: HashMap<String, OwnedValue>,
    ) -> fdo::Result<()> {
        for uri in &uris {
            url::Url::parse(uri)
                .map_err(|error| fdo::Error::InvalidArgs(format!("invalid URI: {error}")))?;
        }
        deliver(
            &self.0,
            PathBuf::from("/"),
            uris.into_iter().map(OsString::from),
            platform_data,
        )
    }

    fn activate_action(
        &self,
        _action_name: String,
        _parameter: Vec<OwnedValue>,
        _platform_data: HashMap<String, OwnedValue>,
    ) -> fdo::Result<()> {
        Err(fdo::Error::NotSupported(
            "this application exports no actions".into(),
        ))
    }
}

#[zbus::interface(name = "com.artisanstreet.Aqua.Instance1", spawn = false)]
impl Launches {
    fn launch(
        &self,
        working_directory: Vec<u8>,
        arguments: Vec<Vec<u8>>,
        platform_data: HashMap<String, OwnedValue>,
    ) -> fdo::Result<()> {
        deliver(
            &self.0,
            OsString::from_vec(working_directory).into(),
            arguments.into_iter().map(OsString::from_vec),
            platform_data,
        )
    }
}

fn object_path(app_id: &AppId) -> String {
    format!("/{}", app_id.as_str().replace('.', "/").replace('-', "_"))
}

async fn acquire(
    connection: &Connection,
    app_id: &AppId,
    on_launch: OnLaunch,
) -> zbus::Result<bool> {
    let path = object_path(app_id);
    let server = connection.object_server();
    server.at(path.as_str(), Desktop(on_launch.clone())).await?;
    server.at(path.as_str(), Launches(on_launch)).await?;
    let reply = connection
        .request_name_with_flags(app_id.as_str(), RequestNameFlags::DoNotQueue.into())
        .await;
    match reply {
        Ok(RequestNameReply::PrimaryOwner) => Ok(true),
        Ok(RequestNameReply::Exists) | Err(zbus::Error::NameTaken) => Ok(false),
        Ok(RequestNameReply::AlreadyOwner | RequestNameReply::InQueue) => {
            unreachable!("a fresh, non-queuing connection cannot own or queue for {app_id}")
        }
        Err(error) => Err(error),
    }
}

async fn forward(
    connection: &Connection,
    app_id: &AppId,
    launch: &SecondLaunch,
) -> zbus::Result<()> {
    let arguments: Vec<&[u8]> = launch
        .arguments
        .iter()
        .map(|argument| argument.as_bytes())
        .collect();
    let platform: HashMap<&str, Value<'_>> = launch
        .activation_token
        .iter()
        .map(|token| (TOKEN, Value::from(token.as_str())))
        .collect();
    connection
        .call_method(
            Some(app_id.as_str()),
            object_path(app_id).as_str(),
            Some(INSTANCE),
            "Launch",
            &(
                launch.working_directory.as_os_str().as_bytes(),
                arguments,
                platform,
            ),
        )
        .await
        .map(|_| ())
}

async fn settle(
    bus: &Bus,
    app_id: &AppId,
    launch: SecondLaunch,
    on_launch: OnLaunch,
) -> Result<Claim, ClaimError> {
    let connection = bus
        .dedicated_connection()
        .await
        .map_err(|source| ClaimError::Bus {
            app_id: app_id.clone(),
            source,
        })?;
    let first = acquire(&connection, app_id, on_launch)
        .await
        .map_err(|source| ClaimError::Name {
            app_id: app_id.clone(),
            source: Box::new(source),
        })?;
    match first {
        true => Ok(Claim::First(FirstInstance {
            connection,
            app_id: app_id.clone(),
        })),
        false => forward(&connection, app_id, &launch)
            .await
            .map(|()| Claim::Done)
            .map_err(|source| ClaimError::Rejected {
                app_id: app_id.clone(),
                source: Box::new(source),
            }),
    }
}

pub fn claim_on(
    bus: &Bus,
    app_id: &AppId,
    launch: SecondLaunch,
    on_launch: OnLaunch,
) -> Result<Claim, ClaimError> {
    zbus::block_on(future::or(settle(bus, app_id, launch, on_launch), async {
        async_io::Timer::after(CLAIM_LIMIT).await;
        Err(ClaimError::Timeout {
            app_id: app_id.clone(),
            after: CLAIM_LIMIT,
        })
    }))
}

pub fn this_launch(
    app_id: &AppId,
    arguments: impl IntoIterator<Item = OsString>,
    activation_token: Option<&OsStr>,
) -> Result<SecondLaunch, ClaimError> {
    let working_directory =
        std::env::current_dir().map_err(|source| ClaimError::WorkingDirectory {
            app_id: app_id.clone(),
            source,
        })?;
    Ok(SecondLaunch::new(
        working_directory,
        arguments,
        activation_token.and_then(OsStr::to_str).map(str::to_owned),
    ))
}
