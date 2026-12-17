#![forbid(unsafe_code)]
#![cfg(target_os = "ios")]

mod backend;

pub use backend::{UiKitIme, UiKitImeError};
