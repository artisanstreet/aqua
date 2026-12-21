#![deny(unsafe_op_in_unsafe_fn)]
#![cfg(target_vendor = "apple")]

pub mod lease;
pub mod looping;
pub mod marked;
pub mod notifications;
pub mod pressure;
pub mod wake_trace;

mod clock;

pub use clock::{from_media_time, now, since_process_start};
