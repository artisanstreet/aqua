use std::env::VarError;
use std::ffi::OsString;

#[cfg(not(target_arch = "wasm32"))]
pub fn var_os(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn var(name: &str) -> Result<String, VarError> {
    std::env::var(name)
}

#[cfg(target_arch = "wasm32")]
pub fn var_os(name: &str) -> Option<OsString> {
    crate::web::switches::get(name).map(OsString::from)
}

#[cfg(target_arch = "wasm32")]
pub fn var(name: &str) -> Result<String, VarError> {
    crate::web::switches::get(name).ok_or(VarError::NotPresent)
}
