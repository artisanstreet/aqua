pub mod capability;
pub mod dialog_protocol;
pub mod drag_out;
pub mod hooks;
pub mod icon;
pub mod input;
pub mod instance;
pub mod manipulation;
pub mod notifications;
pub mod occlusion;
pub mod open;
pub mod pointer;
pub mod services;
pub mod wake_trace;

mod event;

pub use aqua_shell::{picker, regions, timing};
pub use event::{Chrome, FileDrag, Handler, ShellError, ShellEvent, WindowKind, WindowOptions};
pub use hooks::{add_message_hook, set_message_hook, MessageHook, RawMessage};

#[cfg(windows)]
mod apartment;
#[cfg(windows)]
pub mod clipboard;
#[cfg(windows)]
mod composition;
#[cfg(windows)]
pub mod dialogs;
#[cfg(windows)]
mod drop_target;
#[cfg(windows)]
mod foreground;
#[cfg(windows)]
mod fullscreen;
#[cfg(windows)]
mod gaps;
#[cfg(windows)]
mod handle;
#[cfg(windows)]
mod keyboard_capture;
#[cfg(windows)]
pub mod local_time;
#[cfg(windows)]
mod looping;
#[cfg(windows)]
mod material;
#[cfg(windows)]
mod null_trace;
#[cfg(windows)]
pub mod pointer_source;
#[cfg(windows)]
mod popup;
#[cfg(windows)]
pub mod prefs;
#[cfg(windows)]
mod state;
#[cfg(windows)]
pub mod taskbar;
#[cfg(windows)]
mod touchpad;
#[cfg(windows)]
mod window;
#[cfg(windows)]
mod wndproc;

#[cfg(windows)]
pub use foreground::Activation;
#[cfg(windows)]
pub use handle::NativeHandle;
#[cfg(windows)]
pub use looping::{now, pump_sent_messages, quit, run, schedule, set_waitables, Waker};
#[cfg(windows)]
pub use material::MaterialOutcome;
#[cfg(windows)]
pub use window::{Monitor, Window};
