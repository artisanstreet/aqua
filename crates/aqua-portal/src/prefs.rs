mod desktop;

use std::collections::HashMap;
#[cfg(feature = "testing")]
use std::sync::Condvar;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use aqua_core::ClickSettings;
use aqua_protocol::prefs::{DesktopText, SystemPrefs};
use futures_lite::future;
use zbus::zvariant::{OwnedValue, Value};

use crate::bus::{spawn, spawn_stream, Listener, Signal};
use crate::{Bus, Method, PortalError, Wake};
use desktop::{Desktop, Key, Reading};

pub use aqua_protocol::prefs::{prefers_opaque_frame, should_reduce_motion};

pub const STARTUP_TIMEOUT: Duration = Duration::from_millis(300);

const READ_ALL: Method = Method {
    service: "org.freedesktop.portal.Desktop",
    path: "/org/freedesktop/portal/desktop",
    interface: "org.freedesktop.portal.Settings",
    member: "ReadAll",
};

const SETTING_CHANGED: Signal = Signal {
    path: "/org/freedesktop/portal/desktop",
    interface: "org.freedesktop.portal.Settings",
    member: "SettingChanged",
};

enum Phase {
    Reading { desktop: Desktop, changed: Vec<Key> },
    Portal(Desktop),
    Fallback,
}

impl Phase {
    fn view(&self) -> (SystemPrefs, ClickSettings, DesktopText) {
        match self {
            Phase::Reading { desktop, changed } if !changed.is_empty() => (
                desktop.system_prefs(),
                desktop.click_settings(),
                desktop.text(),
            ),
            Phase::Portal(desktop) => (
                desktop.system_prefs(),
                desktop.click_settings(),
                desktop.text(),
            ),
            Phase::Reading { .. } | Phase::Fallback => (
                SystemPrefs::fallback(),
                desktop::default_click_settings(),
                DesktopText::default(),
            ),
        }
    }

    fn change(&mut self, key: Key, reading: &Reading) {
        match self {
            Phase::Reading { desktop, changed } => {
                desktop.set(key, reading);
                changed.push(key);
            }
            Phase::Portal(desktop) => desktop.set(key, reading),
            Phase::Fallback => {
                let mut desktop = Desktop::default();
                desktop.set(key, reading);
                *self = Phase::Portal(desktop);
            }
        }
    }

    fn settle(&mut self, read: Result<Vec<(Key, Reading)>, PortalError>) -> Option<PortalError> {
        let Phase::Reading {
            mut desktop,
            changed,
        } = std::mem::replace(self, Phase::Fallback)
        else {
            panic!("aqua: portal settings settled twice");
        };
        match read {
            Ok(readings) => {
                for (key, reading) in readings.iter().filter(|(key, _)| !changed.contains(key)) {
                    desktop.set(*key, reading);
                }
                *self = Phase::Portal(desktop);
                None
            }
            Err(error) => {
                if !changed.is_empty() {
                    *self = Phase::Portal(desktop);
                }
                Some(error)
            }
        }
    }
}

pub struct Preferences {
    phase: Arc<Mutex<Phase>>,
    #[cfg(feature = "testing")]
    settled: Arc<(Mutex<bool>, Condvar)>,
    _listener: Listener,
}

fn lock(phase: &Mutex<Phase>) -> MutexGuard<'_, Phase> {
    phase.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(feature = "testing")]
fn mark_settled(settled: &(Mutex<bool>, Condvar)) {
    let mut done = settled.0.lock().unwrap_or_else(|error| error.into_inner());
    *done = true;
    settled.1.notify_all();
}

fn reading(value: &Value<'_>) -> Option<Reading> {
    match value {
        Value::Value(inner) => reading(inner),
        Value::U8(value) => Some(Reading::Unsigned(u64::from(*value))),
        Value::U16(value) => Some(Reading::Unsigned(u64::from(*value))),
        Value::U32(value) => Some(Reading::Unsigned(u64::from(*value))),
        Value::U64(value) => Some(Reading::Unsigned(*value)),
        Value::I16(value) => Some(Reading::Signed(i64::from(*value))),
        Value::I32(value) => Some(Reading::Signed(i64::from(*value))),
        Value::I64(value) => Some(Reading::Signed(*value)),
        Value::F64(value) => Some(Reading::Float(*value)),
        Value::Bool(value) => Some(Reading::Bool(*value)),
        Value::Str(text) => Some(Reading::Text(text.as_str().to_owned())),
        Value::Structure(fields) => match fields.fields() {
            [Value::F64(red), Value::F64(green), Value::F64(blue)] => {
                Some(Reading::Triple([*red, *green, *blue]))
            }
            _ => None,
        },
        _ => None,
    }
}

fn readings(all: HashMap<String, HashMap<String, OwnedValue>>) -> Vec<(Key, Reading)> {
    all.iter()
        .flat_map(|(namespace, values)| {
            values
                .iter()
                .filter_map(move |(name, value)| Key::parse(namespace, name).zip(reading(value)))
        })
        .collect()
}

fn apply_change(shared: &Mutex<Phase>, wake: &Wake, message: &zbus::message::Message) {
    let Ok((namespace, name, value)) = message.body().deserialize::<(String, String, OwnedValue)>()
    else {
        return;
    };
    let Some((key, reading)) = Key::parse(&namespace, &name).zip(reading(&value)) else {
        return;
    };
    let changed = {
        let mut phase = lock(shared);
        let before = phase.view();
        phase.change(key, &reading);
        phase.view() != before
    };
    if changed {
        wake();
    }
}

fn finish_read(
    shared: &Mutex<Phase>,
    wake: &Wake,
    read: Result<Vec<(Key, Reading)>, PortalError>,
    #[cfg(feature = "testing")] settled: &(Mutex<bool>, Condvar),
) {
    let (changed, error) = {
        let mut phase = lock(shared);
        let before = phase.view();
        let error = phase.settle(read);
        (phase.view() != before, error)
    };
    if let Some(error) = error {
        eprintln!("aqua: system preferences fall back to defaults: {error}");
    }
    #[cfg(feature = "testing")]
    mark_settled(settled);
    if changed {
        wake();
    }
}

impl Preferences {
    pub fn start(wake: Wake) -> Preferences {
        match Bus::session() {
            Ok(bus) => Self::start_on(&bus, wake),
            Err(error) => {
                eprintln!("aqua: system preferences fall back to defaults: {error}");
                let (listener, _) = Listener::channel();
                Preferences {
                    phase: Arc::new(Mutex::new(Phase::Fallback)),
                    #[cfg(feature = "testing")]
                    settled: Arc::new((Mutex::new(true), Condvar::new())),
                    _listener: listener,
                }
            }
        }
    }

    pub fn start_on(bus: &Bus, wake: Wake) -> Preferences {
        let phase = Arc::new(Mutex::new(Phase::Reading {
            desktop: Desktop::default(),
            changed: Vec::new(),
        }));
        let (listener, stopped) = Listener::channel();
        #[cfg(feature = "testing")]
        let settled = Arc::new((Mutex::new(false), Condvar::new()));
        let shared = phase.clone();
        let bus = bus.clone();
        #[cfg(feature = "testing")]
        let settled_task = settled.clone();
        spawn(async move {
            let connection = match future::or(async { Some(bus.connection().await) }, async {
                let _ = stopped.recv().await;
                None
            })
            .await
            {
                Some(Ok(connection)) => connection,
                Some(Err(error)) => {
                    finish_read(
                        &shared,
                        &wake,
                        Err(error),
                        #[cfg(feature = "testing")]
                        &settled_task,
                    );
                    return;
                }
                None => return,
            };

            match future::or(
                async { Some(Bus::subscribe(&connection, &[SETTING_CHANGED]).await) },
                async {
                    let _ = stopped.recv().await;
                    None
                },
            )
            .await
            {
                Some(Ok(stream)) => {
                    let signal_phase = shared.clone();
                    let signal_wake = wake.clone();
                    spawn_stream(stream, stopped.clone(), move |message| {
                        apply_change(&signal_phase, &signal_wake, message);
                    });
                }
                Some(Err(error)) => {
                    eprintln!("aqua: system preference changes are not followed: {error}");
                }
                None => return,
            }

            let read = future::or(
                async {
                    Some(
                        Bus::call_on::<_, HashMap<String, HashMap<String, OwnedValue>>>(
                            &connection,
                            READ_ALL,
                            &(desktop::NAMESPACES,),
                            STARTUP_TIMEOUT,
                        )
                        .await
                        .map(readings),
                    )
                },
                async {
                    let _ = stopped.recv().await;
                    None
                },
            )
            .await;

            if let Some(read) = read {
                finish_read(
                    &shared,
                    &wake,
                    read,
                    #[cfg(feature = "testing")]
                    &settled_task,
                );
            }
        });
        Preferences {
            phase,
            #[cfg(feature = "testing")]
            settled,
            _listener: listener,
        }
    }

    #[cfg(feature = "testing")]
    pub fn wait_settled(&self, timeout: Duration) -> bool {
        let mut done = self
            .settled
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let deadline = std::time::Instant::now() + timeout;
        while !*done {
            let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) else {
                break;
            };
            let (guard, result) = self
                .settled
                .1
                .wait_timeout(done, remaining)
                .unwrap_or_else(|error| error.into_inner());
            done = guard;
            if result.timed_out() {
                break;
            }
        }
        *done
    }

    pub fn query(&self) -> SystemPrefs {
        self.query_with(|name| std::env::var(name).ok())
    }

    pub fn query_with(&self, lookup: impl Fn(&str) -> Option<String>) -> SystemPrefs {
        self.system().with_overrides(lookup)
    }

    pub fn system(&self) -> SystemPrefs {
        lock(&self.phase).view().0
    }

    pub fn click_settings(&self) -> ClickSettings {
        lock(&self.phase).view().1
    }

    pub fn text(&self) -> DesktopText {
        lock(&self.phase).view().2
    }
}
