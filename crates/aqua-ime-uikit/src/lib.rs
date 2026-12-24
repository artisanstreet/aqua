#![forbid(unsafe_code)]

#[cfg(target_os = "ios")]
mod backend;
pub mod document;

#[cfg(target_os = "ios")]
pub use backend::{UiKitIme, UiKitImeError};
