#![forbid(unsafe_code)]

pub mod analysis;
pub mod blur;
pub mod curve_paint;
pub mod fingerprint;
pub mod graph;
mod ink;
mod layers;
pub mod linear;
pub mod paint;
pub mod plan;
pub mod slug;
pub mod tone;
pub mod validate;

pub use blur::{blur_chain, depth_for, BlurDepth, BlurOutput, BlurRequest};
pub use fingerprint::{Fingerprint, Hasher128};
pub use graph::{PlanLimits, PlanStats, RenderGraph, ResourceDesc};
pub use ink::TextInk;
pub use layers::{LayerCache, LayerFrame};
pub use linear::Linear2;
pub use paint::{
    plan_paint, plan_paint_with, plan_repaint_parts, BackdropBlur, BlurMask, Glyph, GlyphList,
    GlyphRun, GradientQuad, Image, PaintCommand, Quad, Repaint, Shadow, SlugList, SlugRun,
};
pub use plan::{
    Barrier, Blend, ColorMatrix, CompiledShader, CopySampling, Coverage, CustomPassSpec,
    CustomShaderId, Extent, FilterParams, FramePlan, GlyphInstance, Gradient, GradientStop,
    ImageInstance, ImageMask, LoadOp, Pass, PassKind, QuadInstance, ResourceState, ShaderId,
    ShadowCast, ShadowInstance, SolidColor, SolidInstance, SpecConstant, TextureFormat,
    TextureHandle, TextureRef, TransientId, TransientTexture,
};
pub use slug::{SlugInstance, SlugShimmer};
pub use tone::ToneCurve;
pub use validate::{validate, PlanError};
