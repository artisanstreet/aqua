#![forbid(unsafe_code)]

pub mod access;
pub mod badge;
pub mod chrome;
pub mod control;
mod diagnostic;
pub mod geometry;
pub mod gpu;
pub mod ime;
pub mod machine;
pub mod material;
pub mod monitor;
pub mod posture;
pub mod prefs;
pub mod probe;
pub mod render;
pub mod shell;
pub mod time;
pub mod window;

pub use access::{
    A11yAction, A11yActionData, A11yActionRequest, A11yLink, A11yNode, A11yRunContent, A11yScroll,
    A11yText, A11yTextRun, AccessAction, AccessRevision, AccessTreeUpdate,
};
pub use aqua_motion::{MotionCommand, MotionEvent};
pub use badge::{BadgeError, TaskbarBadge};
pub use chrome::{CaptionControl, CaptionRegion, ChromeError, DragRegions};
pub use control::{Pace, Timeline};
pub use diagnostic::{LayerItem, RenderDiagnostic, RenderDiagnosticKind, VectorFeature};
pub use geometry::{AquaWindowId, LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize};
pub use gpu::{
    DeviceStatus, FeatureTier, Features, FrameInputs, FrameReport, GpuBackend, GpuCapabilities,
    GpuError, GpuReadback, MetalSurface, NativeSurface, PresentHint, PresentTimes, RecoveryReport,
    SurfaceId, SurfacePixels, SurfaceTarget, TextureOp, TextureRegion, TextureUpload, UploadBatch,
    WaylandSurface,
};
pub use ime::{
    ImeBackend, ImeBounds, ImeCommand, ImeDocument, ImeEvent, ImeGeometry, ImeHit, ImeLine,
    ImeStop, ImeTraits, Utf16Range,
};
pub use machine::{
    first_divergence, replay, Input as RuntimeInput, Machine, Output as RuntimeOutput, Recorded,
    Recorder,
};
pub use material::MaterialCapability;
pub use monitor::DisplayInfo;
pub use posture::{Band, BarEdge, Bend, ControlBar, Fold, Posture};
pub use render::{
    Feedback, FrameId, GpuEvent, RenderCommand, RenderEvent, RenderInput, RenderOutput, RenderWake,
    SceneDiff, WakeCause,
};
pub use shell::{
    ClipboardImage, ColorScheme, DialogFilter, DialogKind, DialogOutcome, DialogSpec,
    FileDropEvent, OsPreferences, PixelSize, RequestId, ShellCommand, ShellEvent, TitlebarMode,
    WindowKind, WindowMaterial, WindowOp, WindowSpec,
};
pub use time::{Instant, Next};
pub use window::{
    FrameReason, ObservedWindowState, ThemePreference, Titlebar, ViewInsets, WindowError,
    WindowEvent, WindowId, WindowOptions, WindowRequest,
};
