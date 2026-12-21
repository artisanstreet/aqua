#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(target_os = "ios")]
mod adapter;
mod link;

#[cfg(target_os = "ios")]
pub use adapter::UiAccessAdapter;
#[cfg(target_os = "ios")]
pub use aqua_a11y::{Connection, WakeFn};
pub use link::{LinkChange, LinkEvent, TextLink};
