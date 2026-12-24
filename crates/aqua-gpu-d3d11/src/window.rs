pub mod damage;
pub mod mirror;
pub mod pacing;

#[cfg(windows)]
mod backend;
#[cfg(windows)]
mod frame_queue;
#[cfg(windows)]
pub mod timing;
#[cfg(windows)]
mod vblank;

#[cfg(windows)]
pub use frame_queue::MAX_FRAMES_IN_FLIGHT;

#[cfg(windows)]
pub use backend::{
    MemoryBreakdown, PhaseTimes, RecoveryNotice, SurfaceKind, TextureRecovery, WindowBackend,
    WindowOptions, WindowStats,
};
