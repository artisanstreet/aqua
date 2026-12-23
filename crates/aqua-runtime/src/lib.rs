#![forbid(unsafe_code)]

pub mod emitter;
pub mod glide;
pub mod render;
mod runtime;
pub mod scheduler;

pub use emitter::emit_scene_diff;
pub use render::RenderSide;
pub use runtime::{
    DetachedPopup, Diagnostic, FrameWork, GpuState, ImeRequestError, InputDispatchOutcome,
    LocatedRender, NativeTextService, PopupError, PopupFocus, PopupOptions, Runtime, RuntimeError,
    TextFrontier, Work,
};
pub use scheduler::{FrameCause, FrameStats, Scheduler};
