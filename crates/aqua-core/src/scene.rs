//! Scene op vocabulary: the retained paint operations `aqua-ui` commits and
//! `aqua-render` consumes, in painter order.
//!
//! This module defines vocabulary ONLY. The retained incremental store
//! (`insert`/`update`/`remove`, dirty queues, damage) is owned by
//! `aqua-render` and stays there — there is exactly one scene store.
//!
//! Conventions (binding):
//! - Geometry is window-local logical units; the renderer scales to physical.
//! - `BackdropBlur.radius` is in physical pixels at scale 1; renderer scales.
//! - Paint ops never carry GPU handles: images/viewports travel as opaque
//!   `layer` keys namespaced by the media owner.

use crate::color::{Oklch, Srgba8};
pub mod fills;
use crate::geometry::Rect;
use crate::id::{ImageId, NodeId, RawId, ViewportId};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FillPatch {
    pub node: NodeId,
    pub fill: Oklch,
}

/// Layer-namespace tags for `DisplayItem::External.layer` (contract §4).
/// The top two bits disambiguate media frames (`01`) from viewport frames
/// (`10`); the low 62 bits carry `(generation << 32 | index)` with full
/// 32-bit slot indices and 30-bit generations — no silent truncation.
///
/// Capacity contract (binding): handle stores (image slots, viewport slots)
/// MUST retire a slot before its generation exceeds [`LAYER_MAX_GENERATION`]
/// (2^30 − 1 removes of one slot), exactly like the arena's wrap-retirement.
/// The encoders below `assert!` instead of masking: an over-bound generation
/// fails closed rather than aliasing a stale frame.
pub const LAYER_TAG_MEDIA: u64 = 0x4000_0000_0000_0000;
/// Layer-namespace tag for viewport frames, disjoint from media by the top
/// two bits.
pub const LAYER_TAG_VIEWPORT: u64 = 0x8000_0000_0000_0000;
/// Mask selecting the two namespace tag bits.
pub const LAYER_TAG_MASK: u64 = 0xC000_0000_0000_0000;
/// Largest encodable generation (30 bits). Stores retire slots at this bound.
pub const LAYER_MAX_GENERATION: u32 = 0x3FFF_FFFF;

/// Which namespace a layer key belongs to (see [`decode_layer`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerKind {
    /// Image/media frame.
    Media,
    /// Viewport frame.
    Viewport,
}

/// Compute the scene `layer` key for a live image handle. Fail-closed: panics
/// rather than aliasing if the generation exceeds [`LAYER_MAX_GENERATION`]
/// (stores retire slots long before that; see above).
#[must_use]
pub fn media_layer(id: ImageId) -> u64 {
    encode_layer(
        LAYER_TAG_MEDIA,
        id.raw(),
        "media image slot generation overflowed layer capacity",
    )
}

/// Compute the scene `layer` key for a viewport handle. Same fail-closed
/// capacity rule as [`media_layer`].
#[must_use]
pub fn viewport_layer(id: ViewportId) -> u64 {
    encode_layer(
        LAYER_TAG_VIEWPORT,
        id.raw(),
        "viewport slot generation overflowed layer capacity",
    )
}

fn encode_layer(tag: u64, raw: RawId, overflow_msg: &str) -> u64 {
    assert!(
        raw.generation <= LAYER_MAX_GENERATION,
        "{overflow_msg}: {} > {:?}",
        raw.generation,
        LAYER_MAX_GENERATION
    );
    tag | ((raw.generation as u64) << 32) | raw.index as u64
}

/// Split a layer key back into its namespace and handle coordinates. Returns
/// `None` for unknown namespace tags (`00`, `11`). Coordinates alone do not
/// prove liveness — the owning store must still validate the generation.
#[must_use]
pub fn decode_layer(layer: u64) -> Option<(LayerKind, RawId)> {
    let kind = match layer & LAYER_TAG_MASK {
        LAYER_TAG_MEDIA => LayerKind::Media,
        LAYER_TAG_VIEWPORT => LayerKind::Viewport,
        _ => return None,
    };
    let generation = ((layer >> 32) as u32) & LAYER_MAX_GENERATION;
    let index = layer as u32;
    Some((kind, RawId { index, generation }))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapshotTransition {
    pub duration: std::time::Duration,
    pub band: f32,
    pub shimmer: Oklch,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HslaSnapshotTransition {
    pub duration: std::time::Duration,
    pub band: f32,
    pub shimmer: crate::Hsla,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HslSnapshotTransition {
    pub duration: std::time::Duration,
    pub band: f32,
    pub shimmer: crate::HslTextColor,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextColorMap {
    pub start: f32,
    pub end: f32,
    pub target: Oklch,
    pub strength: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HslTextColorMap {
    pub bounds: Rect,
    pub phase: f32,
    pub spread: f32,
    pub target: crate::HslTextColor,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HslTextShimmer {
    pub map: HslTextColorMap,
    pub key: u64,
    pub duration: std::time::Duration,
    pub delay: std::time::Duration,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextShimmer {
    pub key: u64,
    pub spread: f32,
    pub target: crate::HslTextColor,
    pub duration: std::time::Duration,
    pub delay: std::time::Duration,
}

impl TextShimmer {
    #[must_use]
    pub const fn over(self, bounds: Rect) -> HslTextShimmer {
        HslTextShimmer {
            map: HslTextColorMap {
                bounds,
                phase: 0.0,
                spread: self.spread,
                target: self.target,
            },
            key: self.key,
            duration: self.duration,
            delay: self.delay,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowLayer {
    pub dx: f32,
    pub dy: f32,
    pub blur: f32,
    pub spread: f32,
    pub inset: bool,
    pub color: Oklch,
}

impl ShadowLayer {
    pub fn bounds(self, bounds: Rect) -> Rect {
        if self.inset {
            return bounds;
        }
        bounds
            .translate(self.dx, self.dy)
            .inflate(self.spread.max(0.0) + 1.5 * self.blur.max(0.0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HslaShadowLayer {
    pub dx: f32,
    pub dy: f32,
    pub blur: f32,
    pub spread: f32,
    pub inset: bool,
    pub color: crate::Hsla,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SvgTransform {
    pub scale: crate::Point,
    pub translation: crate::Point,
    pub rotation_radians: f32,
}

impl Default for SvgTransform {
    fn default() -> Self {
        Self {
            scale: crate::Point::new(1.0, 1.0),
            translation: crate::Point::ZERO,
            rotation_radians: 0.0,
        }
    }
}

impl SvgTransform {
    #[must_use]
    pub fn placing(self, bounds: Rect) -> crate::Transform2D {
        let center = bounds.center();
        crate::Transform2D::translate(-center.x, -center.y)
            .then(crate::Transform2D::scale(self.scale.x, self.scale.y))
            .then(crate::Transform2D::rotate(self.rotation_radians))
            .then(crate::Transform2D::translate(
                center.x + self.translation.x,
                center.y + self.translation.y,
            ))
    }
}

impl HslaShadowLayer {
    pub fn bounds(self, bounds: Rect) -> Rect {
        if self.inset {
            return bounds;
        }
        bounds
            .translate(self.dx, self.dy)
            .inflate(self.spread.max(0.0) + 1.5 * self.blur.max(0.0))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HslaTextSelection {
    pub bytes: std::ops::Range<usize>,
    pub ink: crate::Hsla,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextOpacityRange {
    pub bytes: std::ops::Range<usize>,
    pub opacity: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TextGradient {
    Linear {
        start: [f32; 2],
        end: [f32; 2],
        colors: [Oklch; 2],
    },
    Radial {
        center: [f32; 2],
        radii: [f32; 2],
        colors: [Oklch; 2],
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum DisplayItem {
    SrgbaRect {
        bounds: Rect,
        fill: Srgba8,
    },
    Shader {
        bounds: Rect,
        program: std::sync::Arc<crate::shader::FragmentShader>,
        parameters: std::sync::Arc<[f32]>,
        animated: bool,
    },
    Shape {
        bounds: Rect,
        damage: Rect,
        program: std::sync::Arc<crate::shape::ShapeProgram>,
        target: Rect,
        transition: crate::shape::ShapeTransition,
    },
    PushQuadPulse(QuadPulse),
    PopQuadPulse,
    PushSpin(Spin),
    PopSpin,
    SvgMask {
        bounds: Rect,
        source: std::sync::Arc<str>,
        tint: Option<crate::Hsla>,
        opacity: f32,
    },
    TransformedSvg {
        bounds: Rect,
        source: std::sync::Arc<str>,
        tint: crate::Hsla,
        opacity: f32,
        transform: SvgTransform,
    },
    HslaShadow {
        bounds: Rect,
        corners: crate::geometry::CornerRadii,
        layer: HslaShadowLayer,
    },
    VectorPath {
        transformed_window_logical_bounds: Rect,
        path: std::sync::Arc<crate::vector::VectorPath>,
    },
    TriangleMesh {
        bounds: Rect,
        corners: crate::geometry::CornerRadii,
        mesh: std::sync::Arc<crate::triangle_mesh::TriangleMesh>,
        style: crate::triangle_mesh::MeshStyle,
    },
    HslaBorder {
        bounds: Rect,
        corners: crate::geometry::CornerRadii,
        widths: crate::geometry::Insets,
        color: crate::Hsla,
        dashed: bool,
    },
    BackgroundPaint {
        bounds: Rect,
        corners: crate::geometry::CornerRadii,
        background: crate::BackgroundPaint,
    },
    Quad {
        bounds: Rect,
        corners: crate::geometry::CornerRadii,
        fill: Oklch,
        border_widths: crate::geometry::Insets,
        border_color: Oklch,
        dashed: bool,
    },
    PushRoundedClip {
        bounds: Rect,
        corners: crate::geometry::CornerRadii,
    },
    PushPathClip {
        bounds: Rect,
        path: std::sync::Arc<crate::vector::VectorPath>,
    },
    Shadow {
        bounds: Rect,
        corners: crate::geometry::CornerRadii,
        layer: ShadowLayer,
    },
    PushTextColorMap(TextColorMap),
    PopTextColorMap,
    PushHslTextColorMap(HslTextColorMap),
    PushHslTextShimmer(HslTextShimmer),
    PopHslTextColorMap,
    PushHslTextColor(crate::Hsla),
    PopHslTextColor,
    PushTextOpacity(std::sync::Arc<[TextOpacityRange]>),
    PopTextOpacity,
    PushHslaTextSelection(HslaTextSelection),
    PopHslaTextSelection,
    PushSourceHslTextColor(crate::HslTextColor),
    PopSourceHslTextColor,
    PushContentBlur {
        bounds: Rect,
        radius: f32,
    },
    PopContentBlur,
    PushTransform(crate::Transform2D),
    PopTransform,
    Image {
        bounds: Rect,
        layer: u64,
        fit: crate::image::ImageFit,
        position: crate::Point,
        source: Rect,
        opacity: f32,
        rounded_clip: f32,
    },
    Vector {
        bounds: Rect,
        source: crate::vector::VectorSource,
        opacity: f32,
    },
    /// Filled rounded rect with optional border and drop shadow.
    Rect {
        /// Bounds in logical units.
        bounds: Rect,
        /// Uniform corner radius.
        radius: f32,
        /// Fill color.
        fill: Oklch,
        /// Border width (0 = no border).
        border_width: f32,
        /// Border color.
        border_color: Oklch,
        /// `(offset_x, offset_y, blur, color)`. `None` = no shadow.
        shadow: Option<(f32, f32, f32, Oklch)>,
    },
    /// Axis-aligned clip for subsequent siblings until matching `PopClip`.
    PushClip {
        /// Clip bounds.
        bounds: Rect,
        /// Uniform corner radius.
        radius: f32,
    },
    PushContentMask {
        bounds: Rect,
    },
    /// End the innermost clip.
    PopClip,
    /// Group opacity multiplier for subsequent siblings until `PopOpacity`.
    PushOpacity(f32),
    /// End the innermost opacity group.
    PopOpacity,
    BackdropBlurRounded {
        bounds: Rect,
        radius: f32,
        corners: crate::geometry::CornerRadii,
    },
    BackdropBlurPath {
        transformed_window_logical_bounds: Rect,
        path: std::sync::Arc<crate::vector::VectorPath>,
        radius: f32,
    },
    /// In-app backdrop blur of content behind this rect.
    BackdropBlur {
        /// Area to blur.
        bounds: Rect,
        /// Blur radius (physical px at scale 1).
        radius: f32,
    },
    /// Text run. Shaping/lookup is owned by the text provider; the renderer
    /// resolves the handle. Layout owns glyph positioning.
    Text {
        /// Top-left origin in logical units.
        at: [f32; 2],
        /// Opaque run key resolved by the text provider.
        run: TextRun,
        gradient: Option<(TextGradient, Rect)>,
        /// Text color.
        color: Oklch,
        /// Additional opacity multiplier.
        opacity: f32,
    },
    /// External texture (image/video/viewport frame) composited in order.
    /// Produced by the media/viewport owner; the renderer only samples the
    /// provided view.
    External {
        /// Bounds in logical units.
        bounds: Rect,
        /// Opaque layer key namespaced by the media owner.
        layer: u64,
        /// Opacity multiplier.
        opacity: f32,
        /// Uniform corner radius of the sampling clip.
        rounded_clip: f32,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct QuadPulse {
    pub start_ms: u32,
    pub period_ms: u32,
    pub min_opacity: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spin {
    pub center: crate::Point,
    pub period_ms: u32,
}

impl DisplayItem {
    pub fn set_fill(&mut self, color: Oklch) -> bool {
        match self {
            Self::Rect { fill, .. } | Self::Quad { fill, .. } => {
                *fill = color;
                true
            }
            Self::SrgbaRect { bounds, .. } => {
                *self = Self::Rect {
                    bounds: *bounds,
                    radius: 0.0,
                    fill: color,
                    border_width: 0.0,
                    border_color: Oklch::TRANSPARENT,
                    shadow: None,
                };
                true
            }
            _ => false,
        }
    }

    pub fn set_srgba(&mut self, color: Srgba8) -> bool {
        match self {
            Self::SrgbaRect { fill, .. } => {
                *fill = color;
                true
            }
            Self::Rect {
                bounds,
                radius: 0.0,
                border_width: 0.0,
                border_color,
                shadow: None,
                ..
            } if border_color.alpha == 0.0 => {
                *self = Self::SrgbaRect {
                    bounds: *bounds,
                    fill: color,
                };
                true
            }
            _ => self.set_fill(color.to_oklch()),
        }
    }

    /// Conservative logical bounds of the item INCLUDING effect footprints
    /// (shadow blur/offset, backdrop sampling padding). Used for damage.
    /// Returns `None` for stack operations (`Pop*`) which cover nothing.
    #[must_use]
    pub fn bounds(&self) -> Option<Rect> {
        match self {
            DisplayItem::SrgbaRect { bounds, .. } => Some(*bounds),
            DisplayItem::Shadow { bounds, layer, .. } => Some(layer.bounds(*bounds)),
            DisplayItem::HslaShadow { bounds, layer, .. } => Some(layer.bounds(*bounds)),
            DisplayItem::Rect { bounds, shadow, .. } => {
                let mut r = *bounds;
                if let Some((ox, oy, blur, _)) = shadow {
                    // Shadow footprint: offset rect expanded by ~3 sigma.
                    let pad = 3.0 * blur.max(0.0);
                    r = Rect::from_edges(
                        (bounds.x + ox.min(0.0) - pad).min(bounds.x - pad),
                        (bounds.y + oy.min(0.0) - pad).min(bounds.y - pad),
                        (bounds.right() + ox.max(0.0) + pad).max(bounds.right() + pad),
                        (bounds.bottom() + oy.max(0.0) + pad).max(bounds.bottom() + pad),
                    );
                }
                Some(r)
            }
            DisplayItem::VectorPath {
                transformed_window_logical_bounds,
                ..
            }
            | DisplayItem::BackdropBlurPath {
                transformed_window_logical_bounds,
                ..
            } => Some(*transformed_window_logical_bounds),
            DisplayItem::SvgMask { bounds, .. } => Some(*bounds),
            DisplayItem::TransformedSvg {
                bounds, transform, ..
            } => Some(bounds.transform(transform.placing(*bounds))),
            DisplayItem::HslaBorder { bounds, .. }
            | DisplayItem::TriangleMesh { bounds, .. }
            | DisplayItem::Shader { bounds, .. }
            | DisplayItem::Shape { bounds, .. }
            | DisplayItem::BackgroundPaint { bounds, .. }
            | DisplayItem::Quad { bounds, .. }
            | DisplayItem::PushRoundedClip { bounds, .. }
            | DisplayItem::PushPathClip { bounds, .. }
            | DisplayItem::Image { bounds, .. }
            | DisplayItem::Vector { bounds, .. }
            | DisplayItem::PushContentBlur { bounds, .. }
            | DisplayItem::PushClip { bounds, .. }
            | DisplayItem::PushContentMask { bounds }
            | DisplayItem::BackdropBlurRounded { bounds, .. }
            | DisplayItem::BackdropBlur { bounds, .. }
            | DisplayItem::External { bounds, .. } => Some(*bounds),
            DisplayItem::Text { at, .. } => {
                // Zero-size anchor; real extents come from the text provider.
                Some(Rect::from_origin_size(
                    crate::geometry::Point::new(at[0], at[1]),
                    crate::geometry::Size::ZERO,
                ))
            }
            DisplayItem::PushTextColorMap(_)
            | DisplayItem::PopTextColorMap
            | DisplayItem::PushHslTextColorMap(_)
            | DisplayItem::PushHslTextShimmer(_)
            | DisplayItem::PopHslTextColorMap
            | DisplayItem::PushHslTextColor(_)
            | DisplayItem::PopHslTextColor
            | DisplayItem::PushTextOpacity(_)
            | DisplayItem::PopTextOpacity
            | DisplayItem::PushHslaTextSelection(_)
            | DisplayItem::PopHslaTextSelection
            | DisplayItem::PushSourceHslTextColor(_)
            | DisplayItem::PopSourceHslTextColor
            | DisplayItem::PushQuadPulse(_)
            | DisplayItem::PopQuadPulse
            | DisplayItem::PushSpin(_)
            | DisplayItem::PopSpin
            | DisplayItem::PopContentBlur
            | DisplayItem::PushOpacity(_)
            | DisplayItem::PopClip
            | DisplayItem::PopOpacity
            | DisplayItem::PushTransform(_)
            | DisplayItem::PopTransform => None,
        }
    }
}

/// Opaque handle to a shaped text run, minted by the text provider and
/// resolved by the renderer. `revision` bumps on every reshape so stale
/// raster caches invalidate.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TextRun {
    /// Run identity.
    pub id: u64,
    /// Shape revision.
    pub revision: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Rect;

    fn red() -> Oklch {
        Oklch::from_hex("#ff0000").unwrap()
    }

    #[test]
    fn shadow_expands_bounds() {
        let item = DisplayItem::Rect {
            bounds: Rect::from_edges(0.0, 0.0, 10.0, 10.0),
            radius: 0.0,
            fill: red(),
            border_width: 0.0,
            border_color: red(),
            shadow: Some((2.0, 4.0, 3.0, red())),
        };
        let b = item.bounds().unwrap();
        assert!(b.x < 0.0 && b.y < 0.0);
        assert!(b.right() > 10.0 && b.bottom() > 10.0);
    }

    #[test]
    fn stack_ops_cover_nothing() {
        assert_eq!(DisplayItem::PopClip.bounds(), None);
        assert_eq!(DisplayItem::PushOpacity(0.5).bounds(), None);
        assert_eq!(DisplayItem::PopOpacity.bounds(), None);
    }

    #[test]
    fn layer_keys_carry_full_generation_and_namespace() {
        use crate::id::{ImageId, ViewportId};
        // Generation above the old 24-bit mask: must survive, not truncate.
        let raw = RawId {
            index: 0xDEAD_BEEF,
            generation: 0x00FF_FFFF,
        };
        let layer = media_layer(ImageId::from_raw(raw));
        assert_eq!(layer & LAYER_TAG_MASK, LAYER_TAG_MEDIA);
        let (kind, back) = decode_layer(layer).expect("known tag decodes");
        assert_eq!(kind, LayerKind::Media);
        assert_eq!(back, raw);
        // Namespaces are disjoint for identical coordinates.
        let vlayer = viewport_layer(ViewportId::from_raw(raw));
        assert_ne!(layer, vlayer);
        let (vkind, vback) = decode_layer(vlayer).expect("known tag decodes");
        assert_eq!(vkind, LayerKind::Viewport);
        assert_eq!(vback, raw);
        // Unknown tags fail closed.
        assert_eq!(decode_layer(0x0000_0000_0000_0001), None);
        assert_eq!(decode_layer(0xC000_0000_0000_0001), None);
        // INVALID handles never form a live key (reserved index decodes only
        // as coordinates; stores still reject it via liveness checks).
        assert!(decode_layer(media_layer(ImageId::from_raw(RawId {
            index: 0,
            generation: 0
        })))
        .is_some());
    }

    #[test]
    #[should_panic(expected = "overflowed layer capacity")]
    fn layer_generation_overflow_fails_closed() {
        use crate::id::ImageId;
        let _ = media_layer(ImageId::from_raw(RawId {
            index: 0,
            generation: LAYER_MAX_GENERATION + 1,
        }));
    }
}
