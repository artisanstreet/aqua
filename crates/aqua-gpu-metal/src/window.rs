pub mod damage;
pub mod pacing;
pub mod placement;

#[cfg(target_vendor = "apple")]
mod backend;
#[cfg(target_vendor = "apple")]
mod layer;
#[cfg(target_vendor = "apple")]
pub mod overlay;

#[cfg(target_vendor = "apple")]
pub use backend::{
    LayerTarget, MemoryBreakdown, PhaseTimes, RecoveryNotice, TextureRecovery, WindowBackend,
    WindowOptions, WindowStats,
};
#[cfg(target_vendor = "apple")]
pub use layer::{Alpha, PresentedWake};
