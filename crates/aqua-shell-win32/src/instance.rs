mod launch;
mod scheme;

pub use launch::{SecondLaunch, MAX_LAUNCH_UNITS};
pub use scheme::{UrlScheme, UrlSchemeError};

#[cfg(windows)]
mod native;
#[cfg(windows)]
mod registration;

#[cfg(windows)]
pub use native::{claim, open_url, Claim, ClaimError, FirstInstance, LaunchHandler};
#[cfg(windows)]
pub use registration::{register_url_scheme, unregister_url_scheme, SchemeRegistrationError};
