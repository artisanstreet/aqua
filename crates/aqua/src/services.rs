use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ops::Deref;
use std::path::PathBuf;
use std::rc::Rc;

use aqua_core::{Reading, Srgba8};
use aqua_protocol::prefs::SystemColors;
use aqua_protocol::{DialogKind, DialogOutcome, DialogSpec, RequestId, WindowMaterial};
use aqua_reactive::{ReadSignal, Scope as ReactiveScope, Stored, WriteSignal};
#[cfg(any(windows, target_os = "linux", target_vendor = "apple"))]
use aqua_shell::notifications::AppIdentity;
use aqua_shell::notifications::{Notification, NotificationError};

#[cfg(target_vendor = "apple")]
use crate::native::platform::shell::notifications::NotificationCenter;
#[cfg(target_os = "linux")]
use aqua_portal::notifications::NotificationCenter;
#[cfg(windows)]
use aqua_shell_win32::notifications::NotificationCenter;

use crate::native::platform::shell;
use crate::{Appearance, ResolvedConfig};

mod clipboard;
mod dialogs;
mod drops;

pub use dialogs::{PickedFile, PickedFolder, SaveOutcome};
pub use drops::{DropService, Dropped};

pub use clipboard::{ClipboardContents, ClipboardFailure, ClipboardOperation, ClipboardService};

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

    pub fn fonts(&self) -> aqua_text::SharedFonts {
        self.context::<Stored<aqua_text::SharedFonts>>()
            .expect("invariant: the application provides its fonts")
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
    high_contrast: ReadSignal<bool>,
    forced_colors: ReadSignal<bool>,
    forced_palette: ReadSignal<Reading<SystemColors>>,
    accent: ReadSignal<Reading<Srgba8>>,
    reduce_motion: ReadSignal<bool>,
    reduce_transparency: ReadSignal<bool>,
    text_scale: ReadSignal<aqua_protocol::prefs::TextScale>,
}

impl Preferences {
    pub fn appearance(self) -> ReadSignal<Appearance> {
        self.appearance
    }

    pub fn high_contrast(self) -> ReadSignal<bool> {
        self.high_contrast
    }

    pub fn forced_colors(self) -> ReadSignal<bool> {
        self.forced_colors
    }

    pub fn forced_palette(self) -> ReadSignal<Reading<SystemColors>> {
        self.forced_palette
    }

    pub fn accent(self) -> ReadSignal<Reading<Srgba8>> {
        self.accent
    }

    pub fn reduce_motion(self) -> ReadSignal<bool> {
        self.reduce_motion
    }

    pub fn reduce_transparency(self) -> ReadSignal<bool> {
        self.reduce_transparency
    }

    pub fn text_scale(self) -> ReadSignal<aqua_protocol::prefs::TextScale> {
        self.text_scale
    }
}

#[derive(Clone, Copy)]
pub struct Platform {
    preferences: Preferences,
    set_appearance: WriteSignal<Appearance>,
    set_high_contrast: WriteSignal<bool>,
    set_forced_colors: WriteSignal<bool>,
    set_forced_palette: WriteSignal<Reading<SystemColors>>,
    set_accent: WriteSignal<Reading<Srgba8>>,
    set_reduce_motion: WriteSignal<bool>,
    set_reduce_transparency: WriteSignal<bool>,
    set_text_scale: WriteSignal<aqua_protocol::prefs::TextScale>,
    #[cfg(any(windows, target_os = "linux", target_vendor = "apple"))]
    notifications: Stored<Notifications>,
    requests: Stored<Rc<RefCell<Requests>>>,
    clipboard: ClipboardService,
    drops: DropService,
}

#[cfg(any(windows, target_os = "linux", target_vendor = "apple"))]
pub struct Notifications {
    identity: Result<AppIdentity, NotificationError>,
    center: Option<NotificationCenter>,
}

#[derive(Clone, Copy)]
#[cfg(any(windows, target_os = "linux", target_vendor = "apple"))]
pub struct NotificationService(Stored<Notifications>);

#[derive(Clone, Copy)]
#[cfg(not(any(windows, target_os = "linux", target_vendor = "apple")))]
pub struct NotificationService;

impl NotificationService {
    #[cfg(any(windows, target_os = "linux", target_vendor = "apple"))]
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

    #[cfg(not(any(windows, target_os = "linux", target_vendor = "apple")))]
    pub fn send(self, _notification: Notification) -> Result<(), NotificationError> {
        Err(NotificationError::Unsupported)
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
    pub fn single(mut self) -> Self {
        self.0.kind = DialogKind::OpenFile { multiple: false };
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
    #[error("file dialog unsupported: {0}")]
    Unsupported(&'static str),
    #[error("could not read {name}: {reason}")]
    Read { name: String, reason: String },
    #[error("could not save {name}: {reason}")]
    Save { name: String, reason: String },
}

type Selection = Box<dyn FnOnce(Result<Vec<PathBuf>, FileDialogError>)>;

#[derive(Default)]
struct Requests {
    queued: VecDeque<(DialogSpec, Selection)>,
    active: HashMap<RequestId, Selection>,
    settled: VecDeque<Box<dyn FnOnce()>>,
    wake: Option<crate::mailbox::Sender<()>>,
}

impl Requests {
    fn wake(&self) {
        if let Some(sender) = &self.wake {
            match sender.send(()) {
                Ok(()) | Err(crate::mailbox::SendError::Full(())) => {}
                Err(crate::mailbox::SendError::Closed(())) => {
                    unreachable!("invariant: a mounted platform service has an open mailbox")
                }
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct Settle(std::rc::Weak<RefCell<Requests>>);

impl Settle {
    pub(crate) fn settle(&self, callback: impl FnOnce() + 'static) {
        if let Some(requests) = self.0.upgrade() {
            let mut requests = requests.borrow_mut();
            requests.settled.push_back(Box::new(callback));
            requests.wake();
        }
    }
}

#[derive(Clone, Copy)]
pub struct DialogService(Stored<Rc<RefCell<Requests>>>);

impl DialogService {
    pub fn pick_files(
        self,
        dialog: FileDialog,
        callback: impl FnOnce(Result<Vec<PathBuf>, FileDialogError>) + 'static,
    ) {
        dialogs::pick_paths(self, dialog.0, Box::new(callback));
    }

    fn settle(self) -> Settle {
        Settle(Rc::downgrade(&self.0.get()))
    }
}

impl Platform {
    pub fn preferences(self) -> Preferences {
        self.preferences
    }
    pub fn clipboard(self) -> ClipboardService {
        self.clipboard
    }
    #[cfg(any(windows, target_os = "linux", target_vendor = "apple"))]
    pub fn notifications(self) -> NotificationService {
        NotificationService(self.notifications)
    }
    #[cfg(not(any(windows, target_os = "linux", target_vendor = "apple")))]
    pub fn notifications(self) -> NotificationService {
        NotificationService
    }
    pub fn drops(self) -> DropService {
        self.drops
    }
    pub(crate) fn dropped_paths(self, paths: &[PathBuf], at: Option<aqua_core::Point>) {
        self.drops.deliver_paths(paths, at);
    }
    pub fn dialogs(self) -> DialogService {
        DialogService(self.requests)
    }
    pub fn open(
        self,
        target: Result<shell::open::OpenTarget, shell::open::OpenError>,
    ) -> Result<(), shell::open::OpenError> {
        target?.execute()
    }
    pub(crate) fn bind(self, sender: crate::mailbox::Sender<()>) {
        self.requests.get().borrow_mut().wake = Some(sender);
    }
    pub(crate) fn dispatch(self, ctx: &mut crate::AppCtx, id: aqua_protocol::AquaWindowId) {
        let requests = self.requests.get();
        {
            let mut state = requests.borrow_mut();
            while let Some((spec, callback)) = state.queued.pop_front() {
                state.active.insert(ctx.dialog(id, spec), callback);
            }
        }
        loop {
            let settled = requests.borrow_mut().settled.pop_front();
            match settled {
                Some(callback) => callback(),
                None => break,
            }
        }
    }
    pub(crate) fn finish(self, id: RequestId, outcome: &DialogOutcome) -> bool {
        let callback = self.requests.get().borrow_mut().active.remove(&id);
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

    pub(crate) fn update_preferences(self, prefs: &aqua_protocol::prefs::SystemPrefs) {
        self.set_appearance.set(appearance(prefs.theme));
        self.set_high_contrast.set(prefs.high_contrast.is_on());
        self.set_forced_colors.set(prefs.forced_colors.is_on());
        self.set_forced_palette
            .set(prefs.forced_colors.palette().into());
        self.set_accent.set(prefs.accent);
        self.set_reduce_motion.set(prefs.reduce_motion.is_on());
        self.set_reduce_transparency
            .set(prefs.reduce_transparency.is_on());
        self.set_text_scale.set(prefs.text_scale);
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
    let (high_contrast, set_high_contrast) = scope.signal(prefs.high_contrast.is_on());
    let (forced_colors, set_forced_colors) = scope.signal(prefs.forced_colors.is_on());
    let (forced_palette, set_forced_palette) = scope.signal(prefs.forced_colors.palette().into());
    let (accent, set_accent) = scope.signal(prefs.accent);
    let (reduce_motion, set_reduce_motion) = scope.signal(prefs.reduce_motion.is_on());
    let (reduce_transparency, set_reduce_transparency) =
        scope.signal(prefs.reduce_transparency.is_on());
    let (text_scale, set_text_scale) = scope.signal(prefs.text_scale);
    let (clipboard_failure, set_clipboard_failure) = scope.signal(None);
    let requests = Rc::new(RefCell::new(Requests::default()));
    let settle = Settle(Rc::downgrade(&requests));
    let requests = scope.stored(requests);
    #[cfg(any(windows, target_os = "linux", target_vendor = "apple"))]
    let identity = config
        .runtime
        .app_id
        .as_ref()
        .ok_or(NotificationError::InvalidIdentity)
        .and_then(|id| AppIdentity::new(id.as_str(), &config.runtime.window.title));
    let platform = Platform {
        preferences: Preferences {
            appearance,
            high_contrast,
            forced_colors,
            forced_palette,
            accent,
            reduce_motion,
            reduce_transparency,
            text_scale,
        },
        set_appearance,
        set_high_contrast,
        set_forced_colors,
        set_forced_palette,
        set_accent,
        set_reduce_motion,
        set_reduce_transparency,
        set_text_scale,
        #[cfg(any(windows, target_os = "linux", target_vendor = "apple"))]
        notifications: scope.stored(Notifications {
            identity,
            center: None,
        }),
        requests,
        clipboard: ClipboardService {
            settle: scope.stored(settle.clone()),
            failure: clipboard_failure,
        },
        drops: DropService {
            settle: scope.stored(settle.clone()),
            receiver: scope.stored(None),
        },
    };
    clipboard::report_failures(settle, set_clipboard_failure);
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
