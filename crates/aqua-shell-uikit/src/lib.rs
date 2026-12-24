#![deny(unsafe_op_in_unsafe_fn)]

pub use aqua_shell::{picker, regions, timing};
pub use aqua_shell::{
    Chrome, FileDrag, Handler, ShellError, ShellEvent, WindowKind, WindowOptions,
};

pub mod model;
mod unsupported;

pub use unsupported::Unsupported;

#[cfg(target_os = "ios")]
pub mod badge;
#[cfg(target_os = "ios")]
pub mod capability;
#[cfg(target_os = "ios")]
pub mod device;
#[cfg(target_os = "ios")]
pub mod dialogs;
#[cfg(target_os = "ios")]
pub mod drag_out;
#[cfg(target_os = "ios")]
pub mod icon;
#[cfg(target_os = "ios")]
pub mod open;
#[cfg(target_os = "ios")]
pub mod passkeys;
#[cfg(target_os = "ios")]
pub mod prefs;
#[cfg(target_os = "ios")]
pub mod push;
#[cfg(target_os = "ios")]
pub mod services;
#[cfg(target_os = "ios")]
pub mod web_sign_in;

#[cfg(target_os = "ios")]
mod access;
#[cfg(target_os = "ios")]
mod app;
#[cfg(target_os = "ios")]
mod clipboard;
#[cfg(target_os = "ios")]
mod controller;
#[cfg(target_os = "ios")]
mod input;
#[cfg(target_os = "ios")]
mod insets;
#[cfg(target_os = "ios")]
mod multi;
#[cfg(target_os = "ios")]
mod posture;
#[cfg(target_os = "ios")]
mod scene;
#[cfg(target_os = "ios")]
mod state;
#[cfg(target_os = "ios")]
mod text;
#[cfg(target_os = "ios")]
mod view;
#[cfg(target_os = "ios")]
mod window;

#[cfg(target_os = "ios")]
pub use access::AccessHooks;
#[cfg(target_os = "ios")]
pub use app::launch;
#[cfg(target_os = "ios")]
pub use aqua_shell_apple::lease::{LayerGeometry, LayerLease};
#[cfg(target_os = "ios")]
pub use aqua_shell_apple::looping::{pump_sent_messages, quit, schedule, Waker};
#[cfg(target_os = "ios")]
pub use aqua_shell_apple::{
    from_media_time, notifications, now, pressure, since_process_start, wake_trace,
};
#[cfg(target_os = "ios")]
pub use text::client::{Deletion, Insertion, TextInputClient, Utf16Range, ViewRect};
#[cfg(target_os = "ios")]
pub use window::{Monitor, Window};
