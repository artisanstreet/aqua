#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
#[path = "web/pressure.rs"]
mod pressure;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
#[path = "web/switches.rs"]
mod switches;
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
#[path = "web/viewport.rs"]
mod viewport;
