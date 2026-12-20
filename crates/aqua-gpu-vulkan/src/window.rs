pub mod damage;
pub mod pacing;
pub mod sizing;

#[cfg(target_os = "linux")]
mod backend;
#[cfg(target_os = "linux")]
mod swapchain;

#[cfg(target_os = "linux")]
pub use backend::{
    MemoryBreakdown, PhaseTimes, RecoveryNotice, TextureRecovery, WindowBackend, WindowOptions,
    WindowStats,
};
#[cfg(target_os = "linux")]
pub use swapchain::{composition, present_mode_for, Alpha, Composition};
