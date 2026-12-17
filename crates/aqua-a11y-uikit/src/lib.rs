#![deny(unsafe_op_in_unsafe_fn)]
#![cfg(target_os = "ios")]

mod adapter;

pub use adapter::UiAccessAdapter;
pub use aqua_a11y::{Connection, WakeFn};
