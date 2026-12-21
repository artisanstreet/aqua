use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use aqua_shell::AppId;
use zbus::zvariant::Value;

use crate::bus::spawn;
use crate::Bus;

pub use aqua_protocol::{BadgeError, TaskbarBadge};

const INTERFACE: &str = "com.canonical.Unity.LauncherEntry";
const PATH_PREFIX: &str = "/com/canonical/unity/launcherentry/";

#[derive(Debug, Default)]
struct CoalesceState {
    latest: Option<u32>,
    running: bool,
}

#[derive(Debug, Default)]
struct Coalescer {
    state: Mutex<CoalesceState>,
}

#[derive(Debug)]
enum Entry {
    Unidentified,
    Identified {
        uri: String,
        path: String,
        coalescer: Arc<Coalescer>,
    },
}

type Report = Arc<dyn Fn(BadgeError) + Send + Sync>;

pub struct Launcher {
    bus: Bus,
    entry: Entry,
    failed: Option<Report>,
}

impl Launcher {
    pub fn new(app_id: Option<AppId>) -> Result<Launcher, BadgeError> {
        let bus = Bus::session().map_err(|error| BadgeError::Native(error.to_string()))?;
        Ok(Self::on(bus, app_id))
    }

    pub fn on(bus: Bus, app_id: Option<AppId>) -> Launcher {
        let entry = match app_id {
            None => Entry::Unidentified,
            Some(app_id) => {
                let uri = format!("application://{app_id}.desktop");
                let path = format!(
                    "{PATH_PREFIX}{}",
                    aqua_shell::notifications::native_tag(&uri)
                );
                Entry::Identified {
                    uri,
                    path,
                    coalescer: Arc::new(Coalescer::default()),
                }
            }
        };
        Launcher {
            bus,
            entry,
            failed: None,
        }
    }

    pub fn on_failure(self, failed: impl Fn(BadgeError) + Send + Sync + 'static) -> Launcher {
        Launcher {
            failed: Some(Arc::new(failed)),
            ..self
        }
    }

    pub fn set_badge(&self, badge: Option<TaskbarBadge>) -> Result<(), BadgeError> {
        let Entry::Identified {
            uri,
            path,
            coalescer,
        } = &self.entry
        else {
            return Err(BadgeError::Unsupported);
        };
        let count = badge.map_or(0, |badge| badge.count);
        let should_spawn = {
            let mut state = coalescer
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            state.latest = Some(count);
            if state.running {
                false
            } else {
                state.running = true;
                true
            }
        };
        if should_spawn {
            let failed = self.failed.clone();
            let bus = self.bus.clone();
            let uri = uri.clone();
            let path = path.clone();
            let coalescer = coalescer.clone();
            spawn(async move {
                loop {
                    let count = {
                        let mut state = coalescer
                            .state
                            .lock()
                            .unwrap_or_else(|error| error.into_inner());
                        match state.latest.take() {
                            Some(count) => count,
                            None => {
                                state.running = false;
                                break;
                            }
                        }
                    };
                    let properties: HashMap<&str, Value<'_>> = HashMap::from([
                        ("count", Value::from(i64::from(count))),
                        ("count-visible", Value::from(count > 0)),
                    ]);
                    if let Err(error) = bus
                        .emit_async(&path, INTERFACE, "Update", &(uri.as_str(), properties))
                        .await
                    {
                        match &failed {
                            Some(failed) => failed(BadgeError::Native(error.to_string())),
                            None => eprintln!("aqua: launcher badge update failed: {error}"),
                        }
                    }
                }
            });
        }
        Ok(())
    }
}
