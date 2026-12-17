pub mod budget;
pub mod selection;

#[cfg(target_vendor = "apple")]
mod device;
#[cfg(target_vendor = "apple")]
mod error;
#[cfg(target_vendor = "apple")]
mod resource;

#[cfg(target_vendor = "apple")]
pub(crate) use device::{describe, InFlight};
#[cfg(target_vendor = "apple")]
pub use device::{Device, DeviceInfo, DeviceOptions, Families};
#[cfg(target_vendor = "apple")]
pub use error::Error;
#[cfg(target_vendor = "apple")]
pub use resource::{Buffer, Texture, TextureDesc, View};
