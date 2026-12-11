use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ops::Deref;
use std::path::PathBuf;
use std::rc::Rc;

use aqua_protocol::{DialogKind, DialogOutcome, DialogSpec, RequestId, WindowMaterial};
use aqua_reactive::{ReadSignal, Scope as ReactiveScope, Stored, WriteSignal};
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
use aqua_shell::notifications::AppIdentity;
use aqua_shell::notifications::{Notification, NotificationError};
use aqua_shell::services::ClipboardError;

#[cfg(target_os = "linux")]
use aqua_portal::notifications::NotificationCenter;
#[cfg(target_os = "macos")]
use aqua_shell_appkit::notifications::NotificationCenter;
#[cfg(windows)]
use aqua_shell_win32::notifications::NotificationCenter;

use crate::native::platform::shell;
use crate::{Appearance, ResolvedConfig};

#[derive(Clone)]
pub struct Scope(pub(crate) ReactiveScope);

impl Deref for Scope {
    type Target = ReactiveScope;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Scope {
    pub fn images(&self) -> crate::ImageAssets {
        self.context::<Stored<crate::ImageAssets>>()
            .expect("invariant: the application provides image assets")
            .get()
    }

    pub fn platform(&self) -> Platform {
        self.context()
            .expect("invariant: the application provides platform services")
    }

    pub fn window(&self) -> WindowState {
        self.context()
            .expect("invariant: the application provides window state")
    }
}

#[derive(Clone, Copy)]
pub struct WindowState {
    target: Stored<Option<WindowTarget>>,
    backdrop: ReadSignal<ResolvedBackdrop>,
    set_backdrop: WriteSignal<ResolvedBackdrop>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ResolvedBackdrop {
    Solid(aqua_core::Oklch),
    Native(WindowMaterial),
}

#[derive(Clone)]
struct WindowTarget {
    id: aqua_protocol::AquaWindowId,
    native: std::rc::Weak<dyn crate::native_window::NativeWindow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    WindowPosition,
    TaskbarBadge,
}

#[derive(Debug, thiserror::Error)]
pub enum CapabilityError {
    #[error("{capability:?} is unavailable: {reason}")]
    Unsupported {
        capability: Capability,
        reason: &'static str,
    },
    #[error("{capability:?} failed: {source}")]
    Badge {
        capability: Capability,
        #[source]
        source: aqua_protocol::BadgeError,
    },
}

impl WindowState {
    pub(crate) fn attach(self, ctx: &crate::AppCtx, id: aqua_protocol::AquaWindowId) {
        self.target.update(|target| {
            *target = ctx
                .native_window(id)
                .map(|native| WindowTarget { id, native })
        });
    }
    fn native(
        self,
        capability: Capability,
    ) -> Result<
        (
            aqua_protocol::AquaWindowId,
            Rc<dyn crate::native_window::NativeWindow>,
        ),
        CapabilityError,
    > {
        self.target
            .get()
            .and_then(|target| Some((target.id, target.native.upgrade()?)))
            .ok_or(CapabilityError::Unsupported {
                capability,
                reason: "window has no native handle",
            })
    }
    pub fn set_position(
        self,
        position: aqua_protocol::PhysicalPosition,
    ) -> Result<(), CapabilityError> {
        let capability = Capability::WindowPosition;
        let (id, native) = self.native(capability)?;
        if let Some(reason) = native.unsupported(&aqua_protocol::WindowRequest::SetOuterPosition(
            id, position,
        )) {
            return Err(CapabilityError::Unsupported { capability, reason });
        }
        native.set_outer_position(position.x, position.y);
        Ok(())
    }
    pub fn set_badge(
        self,
        badge: Option<aqua_protocol::TaskbarBadge>,
    ) -> Result<(), CapabilityError> {
        let capability = Capability::TaskbarBadge;
        let (_, native) = self.native(capability)?;
        native.set_badge(badge).map_err(|error| match error {
            aqua_protocol::BadgeError::Unsupported => CapabilityError::Unsupported {
                capability,
                reason: "desktop does not support a badge for this window",
            },
            source @ aqua_protocol::BadgeError::Native(_) => {
                CapabilityError::Badge { capability, source }
            }
        })
    }

    pub(crate) fn update(self, value: ResolvedBackdrop) {
        self.set_backdrop.set(value);
    }
    pub fn backdrop(self) -> ReadSignal<ResolvedBackdrop> {
        self.backdrop
    }
}

#[derive(Clone, Copy)]
pub struct Preferences {
    appearance: ReadSignal<Appearance>,
}

impl Preferences {
    pub fn appearance(self) -> ReadSignal<Appearance> {
        self.appearance
    }
}

#[derive(Clone, Copy)]
pub struct Platform {
    preferences: Preferences,
    set_appearance: WriteSignal<Appearance>,
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    notifications: Stored<Notifications>,
    dialogs: Stored<Rc<RefCell<Dialogs>>>,
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub struct Notifications {
    identity: Result<AppIdentity, NotificationError>,
    center: Option<NotificationCenter>,
}

#[derive(Clone, Copy)]
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub struct NotificationService(Stored<Notifications>);

#[derive(Clone, Copy)]
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub struct NotificationService;

impl NotificationService {
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    pub fn send(self, notification: Notification) -> Result<(), NotificationError> {
        self.0.update(|state| {
            if state.center.is_none() {
                let identity = state.identity.clone()?;
                state.center = Some(NotificationCenter::new(
                    identity,
                    std::sync::Arc::new(|_| {}),
                )?);
            }
            state
                .center
                .as_mut()
                .expect("invariant: the notification center was initialized")
                .show(notification)
        })
    }

    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    pub fn send(self, _notification: Notification) -> Result<(), NotificationError> {
        Err(NotificationError::Unsupported)
    }
}

pub struct ClipboardService;

impl ClipboardService {
    pub fn write_text(&self, text: impl Into<String>) -> Result<(), ClipboardError> {
        let (mut clipboard, backend) = shell::services::app_clipboard();
        if backend == aqua_shell::services::ClipboardBackend::MemoryFallback {
            return Err(ClipboardError::Unavailable("system clipboard"));
        }
        clipboard.set_text(text.into())
    }
    pub fn read_text(&self) -> Result<Option<String>, ClipboardError> {
        let (mut clipboard, backend) = shell::services::app_clipboard();
        if backend == aqua_shell::services::ClipboardBackend::MemoryFallback {
            return Err(ClipboardError::Unavailable("system clipboard"));
        }
        clipboard.get_text()
    }
}

pub struct FileDialog(DialogSpec);

impl FileDialog {
    pub fn open() -> Self {
        Self(DialogSpec {
            kind: DialogKind::OpenFile { multiple: true },
            title: String::new(),
            filters: Vec::new(),
        })
    }
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.0.title = title.into();
        self
    }
    pub fn filter(mut self, filter: aqua_shell::picker::FileFilter) -> Self {
        self.0.filters.push(aqua_protocol::shell::DialogFilter {
            label: filter.name,
            extensions: filter.extensions,
        });
        self
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FileDialogError {
    #[error("native file dialog failed: {0}")]
    Native(String),
}

type Selection = Box<dyn FnOnce(Result<Vec<PathBuf>, FileDialogError>)>;

#[derive(Default)]
struct Dialogs {
    queued: VecDeque<(DialogSpec, Selection)>,
    active: HashMap<RequestId, Selection>,
    wake: Option<crate::mailbox::Sender<()>>,
}

#[derive(Clone, Copy)]
pub struct DialogService(Stored<Rc<RefCell<Dialogs>>>);

impl DialogService {
    pub fn pick_files(
        self,
        dialog: FileDialog,
        callback: impl FnOnce(Result<Vec<PathBuf>, FileDialogError>) + 'static,
    ) {
        let dialogs = self.0.get();
        let mut state = dialogs.borrow_mut();
        state.queued.push_back((dialog.0, Box::new(callback)));
        if let Some(sender) = &state.wake {
            match sender.send(()) {
                Ok(()) | Err(crate::mailbox::SendError::Full(())) => {}
                Err(crate::mailbox::SendError::Closed(())) => {
                    unreachable!("invariant: a mounted dialog service has an open mailbox")
                }
            }
        }
    }
}

impl Platform {
    pub fn preferences(self) -> Preferences {
        self.preferences
    }
    pub fn clipboard(self) -> ClipboardService {
        ClipboardService
    }
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    pub fn notifications(self) -> NotificationService {
        NotificationService(self.notifications)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    pub fn notifications(self) -> NotificationService {
        NotificationService
    }
    pub fn dialogs(self) -> DialogService {
        DialogService(self.dialogs)
    }
    pub fn open(
        self,
        target: Result<shell::open::OpenTarget, shell::open::OpenError>,
    ) -> Result<(), shell::open::OpenError> {
        target?.execute()
    }
    pub(crate) fn bind(self, sender: crate::mailbox::Sender<()>) {
        self.dialogs.get().borrow_mut().wake = Some(sender);
    }
    pub(crate) fn dispatch(self, ctx: &mut crate::AppCtx, id: aqua_protocol::AquaWindowId) {
        let dialogs = self.dialogs.get();
        let mut state = dialogs.borrow_mut();
        while let Some((spec, callback)) = state.queued.pop_front() {
            state.active.insert(ctx.dialog(id, spec), callback);
        }
    }
    pub(crate) fn finish(self, id: RequestId, outcome: &DialogOutcome) -> bool {
        let callback = self.dialogs.get().borrow_mut().active.remove(&id);
        if let Some(callback) = callback {
            callback(match outcome {
                DialogOutcome::Chosen(paths) => Ok(paths.iter().map(PathBuf::from).collect()),
                DialogOutcome::Dismissed => Ok(Vec::new()),
                DialogOutcome::Failed(message) => Err(FileDialogError::Native(message.clone())),
            });
            true
        } else {
            false
        }
    }
    pub(crate) fn update(self, scheme: aqua_protocol::window::ThemePreference) {
        self.set_appearance.set(appearance(scheme));
    }
}

fn appearance(scheme: aqua_protocol::window::ThemePreference) -> Appearance {
    use aqua_protocol::window::ThemePreference;
    match scheme {
        ThemePreference::Dark => Appearance::Dark,
        ThemePreference::Light => Appearance::Light,
        ThemePreference::Unknown => Appearance::System,
    }
}

pub(crate) fn install(
    scope: &ReactiveScope,
    config: &ResolvedConfig,
    prefs: &aqua_protocol::prefs::SystemPrefs,
) {
    let (appearance, set_appearance) = scope.signal(appearance(prefs.theme));
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    let identity = config
        .runtime
        .app_id
        .as_ref()
        .ok_or(NotificationError::InvalidIdentity)
        .and_then(|id| AppIdentity::new(id.as_str(), &config.runtime.window.title));
    let platform = Platform {
        preferences: Preferences { appearance },
        set_appearance,
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        notifications: scope.stored(Notifications {
            identity,
            center: None,
        }),
        dialogs: scope.stored(Rc::new(RefCell::new(Dialogs::default()))),
    };
    let backdrop = match config.material.resolved() {
        WindowMaterial::Solid => ResolvedBackdrop::Solid(
            config
                .runtime
                .backdrop_color
                .unwrap_or(aqua_core::Oklch::BLACK),
        ),
        material => ResolvedBackdrop::Native(material),
    };
    scope.provide(platform);
    let (backdrop, set_backdrop) = scope.signal(backdrop);
    scope.provide(WindowState {
        target: scope.stored(None),
        backdrop,
        set_backdrop,
    });
}
