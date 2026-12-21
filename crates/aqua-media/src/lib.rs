#![forbid(unsafe_code)]

pub mod atlas;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub mod blob;
pub mod decode;
pub mod hash;
pub mod mesh;
pub mod reduce;
pub mod residency;
mod svg;
pub mod upload;
pub mod vector;
