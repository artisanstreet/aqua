#![forbid(unsafe_code)]
//! `aqua-core`: small platform-neutral contract types shared by every Aqua crate.
//!
//! No windowing or GPU dependency is allowed here. Scene data references GPU-backed
//! resources through IDs and descriptors, never through native handles.

pub mod arena;
pub mod checkpoint;
pub mod click;
pub mod color;
pub mod cursor;
pub mod editing;
pub mod event;
pub mod geometry;
mod hardware_key;
pub mod hash;
pub mod id;
pub mod image;
pub mod scene;
pub mod semantic;
pub mod shader;
pub mod shape;
pub mod triangle_mesh;
pub mod vector;

pub use arena::Arena;
pub use click::ClickSettings;
pub use color::{
    BackgroundPaint, BackgroundStop, ColorProfile, GradientColorSpace, HslTextColor, Hsla, Oklch,
    Srgba8,
};
pub use cursor::CursorIcon;
pub use editing::{
    ClipboardCommand, DeletionUnit, Direction, EditCommand, EditingConventions, Motion,
};
pub use event::{
    ContactSize, EditMenu, Gesture, ImeEvent, InputEvent, Key, KeyEvent, Modifiers, NamedKey,
    Phase, PointerButton, PointerDetail, PointerEvent, PointerKind, PreeditClause,
    PreeditUnderline, Pressure, Reading, ScrollDelta, ScrollPhase, ScrollSource,
    TangentialPressure, TextExit, TextPurpose, Tilt, TouchTarget, Twist,
};
pub use geometry::{CornerRadii, Insets, Point, Rect, Size, Transform2D};
pub use id::{ImageId, NodeId, RawId, ViewportId};
pub use scene::{
    decode_layer, media_layer, viewport_layer, DisplayItem, FillPatch, LayerKind, TextRun,
    LAYER_MAX_GENERATION, LAYER_TAG_MASK, LAYER_TAG_MEDIA, LAYER_TAG_VIEWPORT,
};
pub use semantic::{
    CollectionSemantics, LiveRegion, NumericRangeSemantics, Role, ScrollSemantics, SemanticNode,
};
pub use triangle_mesh::{MeshStyle, MeshVertex, TriangleMesh};

pub use hardware_key::{HardwareKey, HidUsage, KeyChange, KeyboardCapture};
pub use image::ImageRef;

pub use scene::fills::{SrgbaFillBatch, SrgbaFillPatch};
