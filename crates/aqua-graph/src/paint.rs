pub mod rounded;

use std::ops::Deref;
use std::sync::Arc;

use aqua_core::{geometry::Rect, Oklch, Transform2D};

use self::rounded::{pieces, Radii};
use crate::analysis::{intersect, union};
use crate::blur::{blur_chain, depth_for, BlurDepth, BlurRequest};
use crate::graph::{PlanLimits, RenderGraph};
use crate::linear::Linear2;
use crate::plan::{
    Blend, ColorMatrix, CopySampling, Coverage, CustomPassSpec, Extent, FilterParams, FramePlan,
    GlyphInstance, Gradient, ImageInstance, ImageMask, LoadOp, Pass, PassKind, QuadInstance,
    ShaderId, ShadowCast, ShadowInstance, TextureFormat, TextureHandle, TextureRef,
};
use crate::slug::SlugInstance;
use crate::validate::PlanError;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    pub bounds: Rect,
    pub radius: f32,
    pub border_width: f32,
    pub fill: Oklch,
    pub border_color: Oklch,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientQuad {
    pub quad: Quad,
    pub gradient: Gradient,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub bounds: Rect,
    pub radius: f32,
    pub offset: [f32; 2],
    pub sigma: f32,
    pub spread: f32,
    pub color: Oklch,
    pub cast: ShadowCast,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub bounds: Rect,
    pub texels: Rect,
    pub color: Oklch,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GlyphList(Arc<Vec<Glyph>>);

impl GlyphList {
    pub fn retain(&mut self, keep: impl FnMut(&Glyph) -> bool) {
        Arc::make_mut(&mut self.0).retain(keep);
    }

    #[must_use]
    pub fn shares_storage(&self, other: &GlyphList) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Deref for GlyphList {
    type Target = [Glyph];

    fn deref(&self) -> &[Glyph] {
        &self.0
    }
}

impl From<Vec<Glyph>> for GlyphList {
    fn from(glyphs: Vec<Glyph>) -> Self {
        Self(Arc::new(glyphs))
    }
}

impl FromIterator<Glyph> for GlyphList {
    fn from_iter<I: IntoIterator<Item = Glyph>>(glyphs: I) -> Self {
        Self(Arc::new(glyphs.into_iter().collect()))
    }
}

impl PartialEq<Vec<Glyph>> for GlyphList {
    fn eq(&self, other: &Vec<Glyph>) -> bool {
        self.0.as_slice() == other.as_slice()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GlyphRun {
    pub ink: Option<crate::TextInk>,
    pub atlas: TextureHandle,
    pub coverage: Coverage,
    pub glyphs: GlyphList,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SlugList(Arc<Vec<SlugInstance>>);

impl Deref for SlugList {
    type Target = [SlugInstance];

    fn deref(&self) -> &[SlugInstance] {
        &self.0
    }
}

impl From<Vec<SlugInstance>> for SlugList {
    fn from(glyphs: Vec<SlugInstance>) -> Self {
        Self(Arc::new(glyphs))
    }
}

impl FromIterator<SlugInstance> for SlugList {
    fn from_iter<I: IntoIterator<Item = SlugInstance>>(glyphs: I) -> Self {
        Self(Arc::new(glyphs.into_iter().collect()))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SlugRun {
    pub ink: Option<crate::TextInk>,
    pub store: TextureHandle,
    pub glyphs: SlugList,
    pub shimmer: Option<crate::slug::SlugShimmer>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Image {
    pub source: TextureHandle,
    pub bounds: Rect,
    pub texels: Rect,
    pub radius: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurMask {
    pub source: TextureHandle,
    pub bounds: Rect,
    pub texels: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackdropBlur {
    pub bounds: Rect,
    pub radius: f32,
    pub corner_radius: f32,
    pub mask: Option<BlurMask>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PaintCommand {
    Quad(Quad),
    GradientQuad(GradientQuad),
    Shadow(Shadow),
    Glyphs(GlyphRun),
    Image(Image),
    Slug(SlugRun),
    Linear {
        linear: Linear2,
        leaf: Box<PaintCommand>,
    },
    Transformed {
        transform: Transform2D,
        commands: Vec<PaintCommand>,
    },
    BackdropBlur(BackdropBlur),
    PushClip(Rect),
    PushRoundedClip {
        rect: Rect,
        radius: f32,
    },
    PushCornerClip {
        rect: Rect,
        radii: Radii,
    },
    PushMask {
        bounds: Rect,
        tiles: Vec<BlurMask>,
    },
    PopClip,
    PushOpacity(f32),
    PopOpacity,
    PushContentBlur {
        bounds: Rect,
        radius: f32,
    },
    PopContentBlur,
    PushColorMatrix {
        bounds: Rect,
        matrix: ColorMatrix,
    },
    PopColorMatrix,
    PushCustomEffect {
        bounds: Rect,
        spec: CustomPassSpec,
    },
    PopCustomEffect,
}

#[derive(Clone, Debug)]
enum Effect {
    Blur(f32),
    ColorMatrix(ColorMatrix),
    Custom(Box<CustomPassSpec>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EffectKind {
    Blur,
    ColorMatrix,
    Custom,
}

impl Effect {
    fn kind(&self) -> EffectKind {
        match self {
            Effect::Blur(_) => EffectKind::Blur,
            Effect::ColorMatrix(_) => EffectKind::ColorMatrix,
            Effect::Custom(_) => EffectKind::Custom,
        }
    }
}

#[derive(Clone, Debug)]
enum Leaf {
    Quad(Quad, Option<Gradient>, Linear2),
    Shadow(Shadow),
    Glyphs(GlyphRun),
    Slug(SlugRun),
    Image(Image, Linear2),
    Transformed {
        transform: Transform2D,
        region: PixelRegion,
        children: Vec<Node>,
    },
    Backdrop(BackdropBlur),
}

#[derive(Clone, Debug)]
enum Node {
    Leaf(Leaf),
    Clip(Rect, Vec<Node>),
    RoundedClip {
        rect: Rect,
        radii: Radii,
        children: Vec<Node>,
    },
    Masked {
        bounds: Rect,
        tiles: Vec<BlurMask>,
        children: Vec<Node>,
    },
    Group(f32, Vec<Node>),
    Effect {
        bounds: Rect,
        effect: Effect,
        children: Vec<Node>,
    },
}

enum Frame {
    Clip(Rect),
    RoundedClip { rect: Rect, radii: Radii },
    Masked { bounds: Rect, tiles: Vec<BlurMask> },
    Group(f32),
    Effect { bounds: Rect, effect: Effect },
}

type Stack = Vec<(Option<Frame>, Vec<Node>)>;

fn pop_effect(stack: &mut Stack, expected: EffectKind) -> Result<(), PlanError> {
    let (frame, children) = stack.pop().ok_or(PlanError::UnbalancedPop)?;
    match frame {
        Some(Frame::Effect { bounds, effect }) if effect.kind() == expected => {
            stack
                .last_mut()
                .ok_or(PlanError::UnbalancedPop)?
                .1
                .push(Node::Effect {
                    bounds,
                    effect,
                    children,
                });
            Ok(())
        }
        _ => Err(PlanError::UnbalancedPop),
    }
}

fn parse(commands: &[PaintCommand]) -> Result<Vec<Node>, PlanError> {
    let mut stack: Vec<(Option<Frame>, Vec<Node>)> = vec![(None, Vec::new())];
    let push = |stack: &mut Vec<(Option<Frame>, Vec<Node>)>, node: Node| {
        stack.last_mut().expect("root frame").1.push(node)
    };
    for command in commands {
        match command {
            PaintCommand::Quad(quad) => push(
                &mut stack,
                Node::Leaf(Leaf::Quad(*quad, None, Linear2::IDENTITY)),
            ),
            PaintCommand::GradientQuad(item) => push(
                &mut stack,
                Node::Leaf(Leaf::Quad(
                    item.quad,
                    Some(item.gradient),
                    Linear2::IDENTITY,
                )),
            ),
            PaintCommand::Slug(run) => push(&mut stack, Node::Leaf(Leaf::Slug(run.clone()))),
            PaintCommand::Linear { linear, leaf } => {
                let leaf = match &**leaf {
                    PaintCommand::Quad(quad) => Leaf::Quad(*quad, None, *linear),
                    PaintCommand::GradientQuad(item) => {
                        Leaf::Quad(item.quad, Some(item.gradient), *linear)
                    }
                    PaintCommand::Image(image) => Leaf::Image(*image, *linear),
                    _ => return Err(PlanError::NotTransformable),
                };
                push(&mut stack, Node::Leaf(leaf));
            }
            PaintCommand::Transformed {
                transform,
                commands,
            } => {
                let children = parse(commands)?;
                if !Linear2::of(*transform).is_invertible()
                    || !transform.tx.is_finite()
                    || !transform.ty.is_finite()
                {
                    continue;
                }
                let mut inner = Vec::new();
                units(&children, None, &mut inner);
                if let Some(region) = inner.into_iter().reduce(union).and_then(pixel_region) {
                    push(
                        &mut stack,
                        Node::Leaf(Leaf::Transformed {
                            transform: *transform,
                            region,
                            children,
                        }),
                    );
                }
            }
            PaintCommand::Shadow(shadow) => push(&mut stack, Node::Leaf(Leaf::Shadow(*shadow))),
            PaintCommand::Glyphs(run) => push(&mut stack, Node::Leaf(Leaf::Glyphs(run.clone()))),
            PaintCommand::Image(image) => push(
                &mut stack,
                Node::Leaf(Leaf::Image(*image, Linear2::IDENTITY)),
            ),
            PaintCommand::BackdropBlur(blur) => push(&mut stack, Node::Leaf(Leaf::Backdrop(*blur))),
            PaintCommand::PushClip(rect) => stack.push((Some(Frame::Clip(*rect)), Vec::new())),
            PaintCommand::PushRoundedClip { rect, radius } => stack.push((
                Some(Frame::RoundedClip {
                    rect: *rect,
                    radii: Radii::uniform(*radius),
                }),
                Vec::new(),
            )),
            PaintCommand::PushCornerClip { rect, radii } => stack.push((
                Some(Frame::RoundedClip {
                    rect: *rect,
                    radii: *radii,
                }),
                Vec::new(),
            )),
            PaintCommand::PushMask { bounds, tiles } => stack.push((
                Some(Frame::Masked {
                    bounds: *bounds,
                    tiles: tiles.clone(),
                }),
                Vec::new(),
            )),
            PaintCommand::PushOpacity(opacity) => {
                stack.push((Some(Frame::Group(*opacity)), Vec::new()))
            }
            PaintCommand::PushContentBlur { bounds, radius } => stack.push((
                Some(Frame::Effect {
                    bounds: *bounds,
                    effect: Effect::Blur(*radius),
                }),
                Vec::new(),
            )),
            PaintCommand::PushColorMatrix { bounds, matrix } => stack.push((
                Some(Frame::Effect {
                    bounds: *bounds,
                    effect: Effect::ColorMatrix(*matrix),
                }),
                Vec::new(),
            )),
            PaintCommand::PushCustomEffect { bounds, spec } => stack.push((
                Some(Frame::Effect {
                    bounds: *bounds,
                    effect: Effect::Custom(Box::new(spec.clone())),
                }),
                Vec::new(),
            )),
            PaintCommand::PopClip => {
                let (frame, children) = stack.pop().ok_or(PlanError::UnbalancedPop)?;
                match frame {
                    Some(Frame::Clip(rect)) => push(&mut stack, Node::Clip(rect, children)),
                    Some(Frame::RoundedClip { rect, radii }) => push(
                        &mut stack,
                        Node::RoundedClip {
                            rect,
                            radii,
                            children,
                        },
                    ),
                    Some(Frame::Masked { bounds, tiles }) => push(
                        &mut stack,
                        Node::Masked {
                            bounds,
                            tiles,
                            children,
                        },
                    ),
                    _ => return Err(PlanError::UnbalancedPop),
                }
            }
            PaintCommand::PopOpacity => {
                let (frame, children) = stack.pop().ok_or(PlanError::UnbalancedPop)?;
                match frame {
                    Some(Frame::Group(opacity)) => push(&mut stack, Node::Group(opacity, children)),
                    _ => return Err(PlanError::UnbalancedPop),
                }
            }
            PaintCommand::PopContentBlur => pop_effect(&mut stack, EffectKind::Blur)?,
            PaintCommand::PopColorMatrix => pop_effect(&mut stack, EffectKind::ColorMatrix)?,
            PaintCommand::PopCustomEffect => pop_effect(&mut stack, EffectKind::Custom)?,
        }
        if stack.is_empty() {
            return Err(PlanError::UnbalancedPop);
        }
    }
    match stack.len() {
        1 => Ok(stack.pop().expect("root frame").1),
        _ => Err(PlanError::UnclosedScope),
    }
}

fn leaf_bounds(leaf: &Leaf) -> Option<Rect> {
    match leaf {
        Leaf::Quad(quad, _, linear) => Some(linear.cover(quad.bounds)),
        Leaf::Shadow(shadow) => Some(
            ShadowInstance {
                bounds: shadow.bounds,
                radius: shadow.radius,
                offset: shadow.offset,
                sigma: shadow.sigma,
                spread: shadow.spread,
                color: shadow.color,
                clip: None,
                opacity: 1.0,
                cast: shadow.cast,
            }
            .covered(),
        ),
        Leaf::Glyphs(run) => run.glyphs.iter().map(|glyph| glyph.bounds).reduce(union),
        Leaf::Slug(run) => run.glyphs.iter().map(SlugInstance::covered).reduce(union),
        Leaf::Image(image, linear) => Some(linear.cover(image.bounds)),
        Leaf::Transformed {
            transform, region, ..
        } => Some(region.rect.transform(*transform)),
        Leaf::Backdrop(blur) => Some(blur.bounds),
    }
}

fn clipped(rect: Rect, clip: Option<Rect>) -> Option<Rect> {
    match clip {
        Some(clip) => intersect(rect, clip),
        None => Some(rect),
    }
}

fn units(nodes: &[Node], clip: Option<Rect>, out: &mut Vec<Rect>) {
    for node in nodes {
        match node {
            Node::Leaf(leaf) => {
                if let Some(rect) = leaf_bounds(leaf).and_then(|rect| clipped(rect, clip)) {
                    out.push(rect);
                }
            }
            Node::Clip(rect, children) => {
                let next = clipped(*rect, clip);
                if let Some(next) = next {
                    units(children, Some(next), out);
                }
            }
            Node::RoundedClip { rect, children, .. }
            | Node::Masked {
                bounds: rect,
                children,
                ..
            } => {
                if let Some(next) = clipped(*rect, clip) {
                    let mut inner = Vec::new();
                    units(children, Some(next), &mut inner);
                    if let Some(total) = inner.into_iter().reduce(union) {
                        out.push(total);
                    }
                }
            }
            Node::Group(_, children) => {
                let mut inner = Vec::new();
                units(children, clip, &mut inner);
                if let Some(total) = inner.into_iter().reduce(union) {
                    out.push(total);
                }
            }
            Node::Effect {
                bounds,
                effect,
                children,
            } => {
                let mut inner = Vec::new();
                units(children, clip, &mut inner);
                let generated = children.is_empty() && matches!(effect, Effect::Custom(_));
                if (generated || !inner.is_empty())
                    && let Some(rect) = clipped(*bounds, clip)
                {
                    out.push(rect);
                }
            }
        }
    }
}

const FOLD_LIMIT: usize = 512;
const CORNER_SPLIT_MIN_PIXELS: f32 = 65536.0;

struct CornerSplit {
    bands: [Rect; 3],
    corners: [(Rect, f32); 4],
}

fn corner_split(rect: Rect, radii: Radii, bounded: Rect) -> Option<CornerSplit> {
    if bounded.w * bounded.h < CORNER_SPLIT_MIN_PIXELS {
        return None;
    }
    let radius = radii.max();
    let (left, top, right, bottom) = (rect.x, rect.y, rect.right(), rect.bottom());
    let inner_left = (left + radius).ceil();
    let inner_top = (top + radius).ceil();
    let inner_right = (right - radius).floor();
    let inner_bottom = (bottom - radius).floor();
    (inner_left < inner_right && inner_top < inner_bottom).then(|| CornerSplit {
        bands: [
            Rect::from_edges(inner_left, top, inner_right, inner_top),
            Rect::from_edges(left, inner_top, right, inner_bottom),
            Rect::from_edges(inner_left, inner_bottom, inner_right, bottom),
        ],
        corners: [
            (
                Rect::from_edges(left, top, inner_left, inner_top),
                radii.top_left,
            ),
            (
                Rect::from_edges(inner_right, top, right, inner_top),
                radii.top_right,
            ),
            (
                Rect::from_edges(left, inner_bottom, inner_left, bottom),
                radii.bottom_left,
            ),
            (
                Rect::from_edges(inner_right, inner_bottom, right, bottom),
                radii.bottom_right,
            ),
        ],
    })
}

const CURVE_COVERAGE: f32 = 0.5;
const NESTING_SLACK: f32 = 0.01;

fn reaches_corners(children: &[Node], bounded: Rect, rect: Rect, radii: Radii) -> bool {
    spills(children, Some(bounded), rect, radii)
}

fn spills(nodes: &[Node], clip: Option<Rect>, rect: Rect, radii: Radii) -> bool {
    nodes.iter().any(|node| match node {
        Node::Leaf(leaf) => leaf_spills(leaf, clip, rect, radii),
        Node::Clip(inner, children)
        | Node::Masked {
            bounds: inner,
            children,
            ..
        } => clipped(*inner, clip).is_some_and(|next| spills(children, Some(next), rect, radii)),
        Node::RoundedClip {
            rect: inner,
            radii: inner_radii,
            children,
        } => {
            let smallest = inner_radii
                .top_left
                .min(inner_radii.top_right)
                .min(inner_radii.bottom_right)
                .min(inner_radii.bottom_left);
            !nests_inside(*inner, smallest, rect, radii)
                && clipped(*inner, clip)
                    .is_some_and(|next| spills(children, Some(next), rect, radii))
        }
        Node::Group(_, children) => spills(children, clip, rect, radii),
        Node::Effect { bounds, .. } => {
            clipped(*bounds, clip).is_some_and(|area| outside_curve(area, rect, radii))
        }
    })
}

fn leaf_spills(leaf: &Leaf, clip: Option<Rect>, rect: Rect, radii: Radii) -> bool {
    let shaped = match leaf {
        Leaf::Quad(quad, _, linear) if linear.is_identity() => Some((quad.bounds, quad.radius)),
        Leaf::Image(image, linear) if linear.is_identity() => Some((image.bounds, image.radius)),
        _ => None,
    };
    if shaped.is_some_and(|(bounds, radius)| nests_inside(bounds, radius, rect, radii)) {
        return false;
    }
    leaf_bounds(leaf)
        .and_then(|bounds| clipped(bounds, clip))
        .is_some_and(|unit| outside_curve(unit, rect, radii))
}

fn nests_inside(bounds: Rect, radius: f32, rect: Rect, radii: Radii) -> bool {
    let effective = radius.min(bounds.w * 0.5).min(bounds.h * 0.5);
    bounds.x >= rect.x - NESTING_SLACK
        && bounds.y >= rect.y - NESTING_SLACK
        && bounds.right() <= rect.right() + NESTING_SLACK
        && bounds.bottom() <= rect.bottom() + NESTING_SLACK
        && effective + NESTING_SLACK >= radii.max()
}

fn outside_curve(unit: Rect, rect: Rect, radii: Radii) -> bool {
    let (left, top, right, bottom) = (rect.x, rect.y, rect.right(), rect.bottom());
    let beyond = |point: [f32; 2], center: [f32; 2], toward: [f32; 2], radius: f32| {
        let dx = (point[0] - center[0]) * toward[0];
        let dy = (point[1] - center[1]) * toward[1];
        dx > 0.0 && dy > 0.0 && dx.hypot(dy) > radius - CURVE_COVERAGE
    };
    beyond(
        [unit.x, unit.y],
        [left + radii.top_left, top + radii.top_left],
        [-1.0, -1.0],
        radii.top_left,
    ) || beyond(
        [unit.right(), unit.y],
        [right - radii.top_right, top + radii.top_right],
        [1.0, -1.0],
        radii.top_right,
    ) || beyond(
        [unit.right(), unit.bottom()],
        [right - radii.bottom_right, bottom - radii.bottom_right],
        [1.0, 1.0],
        radii.bottom_right,
    ) || beyond(
        [unit.x, unit.bottom()],
        [left + radii.bottom_left, bottom - radii.bottom_left],
        [-1.0, 1.0],
        radii.bottom_left,
    )
}

fn backdrops(nodes: &[Node], clip: Option<Rect>, out: &mut Vec<Rect>) {
    for node in nodes {
        match node {
            Node::Leaf(Leaf::Backdrop(blur)) => out.extend(clipped(blur.bounds, clip)),
            Node::Leaf(_) => {}
            Node::Clip(rect, children)
            | Node::RoundedClip { rect, children, .. }
            | Node::Masked {
                bounds: rect,
                children,
                ..
            } => {
                if let Some(next) = clipped(*rect, clip) {
                    backdrops(children, Some(next), out);
                }
            }
            Node::Group(_, children) | Node::Effect { children, .. } => {
                backdrops(children, clip, out)
            }
        }
    }
}

fn reads_backdrop(children: &[Node], clip: Option<Rect>) -> bool {
    let mut found = Vec::new();
    backdrops(children, clip, &mut found);
    !found.is_empty()
}

fn backdrops_inside(children: &[Node], clip: Option<Rect>, band: Rect) -> bool {
    let mut found = Vec::new();
    backdrops(children, clip, &mut found);
    found.into_iter().all(|rect| {
        rect.x >= band.x
            && rect.y >= band.y
            && rect.right() <= band.right()
            && rect.bottom() <= band.bottom()
    })
}

fn draws_subpixel_text(nodes: &[Node]) -> bool {
    nodes.iter().any(|node| match node {
        Node::Leaf(Leaf::Glyphs(run)) => run.coverage == Coverage::Subpixel,
        Node::Leaf(_) => false,
        Node::Clip(_, children)
        | Node::RoundedClip { children, .. }
        | Node::Masked { children, .. }
        | Node::Group(_, children)
        | Node::Effect { children, .. } => draws_subpixel_text(children),
    })
}

fn foldable(children: &[Node], clip: Option<Rect>) -> bool {
    let mut rects = Vec::new();
    units(children, clip, &mut rects);
    if rects.len() > FOLD_LIMIT {
        return false;
    }
    rects.sort_by(|a, b| a.x.total_cmp(&b.x));
    rects.iter().enumerate().all(|(index, rect)| {
        rects[index + 1..]
            .iter()
            .take_while(|other| other.x < rect.right())
            .all(|other| intersect(*rect, *other).is_none())
    })
}

#[derive(Clone, Copy)]
struct Behind {
    target: TextureRef,
    origin: [f32; 2],
    extent: Extent,
}

impl Behind {
    fn area(&self) -> Rect {
        Rect {
            x: self.origin[0],
            y: self.origin[1],
            w: self.extent.width as f32,
            h: self.extent.height as f32,
        }
    }
}

#[derive(Clone, Copy)]
struct Context {
    clip: Option<Rect>,
    opacity: f32,
    target: TextureRef,
    origin: [f32; 2],
    extent: Extent,
    behind: Option<Behind>,
}

impl Context {
    fn area(&self) -> Rect {
        Rect {
            x: self.origin[0],
            y: self.origin[1],
            w: self.extent.width as f32,
            h: self.extent.height as f32,
        }
    }

    fn local(&self, rect: Rect) -> Rect {
        Rect {
            x: rect.x - self.origin[0],
            y: rect.y - self.origin[1],
            ..rect
        }
    }

    fn local_clip(&self) -> Option<Rect> {
        self.clip.map(|clip| self.local(clip))
    }

    fn local_gradient(&self, gradient: Gradient) -> Gradient {
        Gradient {
            start: [
                gradient.start[0] - self.origin[0],
                gradient.start[1] - self.origin[1],
            ],
            end: [
                gradient.end[0] - self.origin[0],
                gradient.end[1] - self.origin[1],
            ],
            stops: gradient.stops,
        }
    }

    fn image_mask(&self, mask: BlurMask) -> ImageMask {
        let at = self.local(mask.bounds);
        let scale = [
            mask.texels.w / at.w.max(1.0e-4),
            mask.texels.h / at.h.max(1.0e-4),
        ];
        ImageMask {
            source: TextureRef::Persistent(mask.source),
            offset: [
                mask.texels.x - at.x * scale[0],
                mask.texels.y - at.y * scale[1],
            ],
            scale,
        }
    }

    fn layer(&self, target: TextureRef, region: PixelRegion) -> Context {
        Context {
            clip: self.clip,
            opacity: 1.0,
            target,
            origin: [region.rect.x, region.rect.y],
            extent: region.extent,
            behind: Some(self.backdrop()),
        }
    }

    fn backdrop(&self) -> Behind {
        self.behind.unwrap_or(Behind {
            target: self.target,
            origin: self.origin,
            extent: self.extent,
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct PixelRegion {
    rect: Rect,
    extent: Extent,
}

fn pixel_region(rect: Rect) -> Option<PixelRegion> {
    let (left, top) = (rect.x.floor(), rect.y.floor());
    let (right, bottom) = (rect.right().ceil(), rect.bottom().ceil());
    (right > left && bottom > top).then(|| PixelRegion {
        rect: Rect::from_edges(left, top, right, bottom),
        extent: Extent::new((right - left) as u32, (bottom - top) as u32),
    })
}

fn children_region(
    children: &[Node],
    clip: Option<Rect>,
    context: &Context,
) -> Option<PixelRegion> {
    let mut inner = Vec::new();
    units(children, clip, &mut inner);
    inner
        .into_iter()
        .reduce(union)
        .and_then(|total| intersect(total, context.area()))
        .and_then(pixel_region)
}

fn on_grid(shown: Rect, zone: Rect, grid: f32) -> Option<Rect> {
    let after = |edge: f32, start: f32| start + ((edge - start) / grid).ceil() * grid;
    let before = |edge: f32, start: f32| start + ((edge - start) / grid).floor() * grid;
    let cut = Rect::from_edges(
        after(shown.x, zone.x),
        after(shown.y, zone.y),
        match shown.right() < zone.right() {
            true => before(shown.right(), zone.x),
            false => zone.right(),
        },
        match shown.bottom() < zone.bottom() {
            true => before(shown.bottom(), zone.y),
            false => zone.bottom(),
        },
    );
    (!cut.is_empty()).then_some(cut)
}

#[derive(Clone, Copy)]
enum Scope {
    Frame,
    Part,
}

struct Emitter {
    graph: RenderGraph,
    scope: Scope,
}

impl Emitter {
    fn written(&self, target: TextureRef) -> bool {
        target == TextureRef::Surface || self.graph.has_writer(target)
    }

    fn draw(&mut self, kind: PassKind, reads: Vec<TextureRef>, target: TextureRef) {
        self.graph.push(Pass::new(kind, reads, vec![target]));
    }

    fn emit(&mut self, nodes: &[Node], context: Context) {
        nodes.iter().for_each(|node| self.node(node, context));
    }

    fn node(&mut self, node: &Node, context: Context) {
        match node {
            Node::Leaf(leaf) => self.leaf(leaf, context),
            Node::Clip(rect, children) => {
                if let Some(clip) = clipped(*rect, context.clip) {
                    self.emit(
                        children,
                        Context {
                            clip: Some(clip),
                            ..context
                        },
                    );
                }
            }
            Node::RoundedClip {
                rect,
                radii,
                children,
            } => self.rounded_clip(*rect, *radii, children, context),
            Node::Masked {
                bounds,
                tiles,
                children,
            } => self.masked(*bounds, tiles, children, context),
            Node::Group(opacity, children) => {
                let combined = context.opacity * opacity.clamp(0.0, 1.0);
                if combined <= 0.0 || children.is_empty() {
                    return;
                }
                if combined >= 1.0 || foldable(children, context.clip) {
                    self.emit(
                        children,
                        Context {
                            opacity: combined,
                            ..context
                        },
                    );
                    return;
                }
                let Some(region) = children_region(children, context.clip, &context) else {
                    return;
                };
                let layer = self.graph.create(region.extent, TextureFormat::Rgba16Float);
                if context.behind.is_none() && draws_subpixel_text(children) {
                    let inner = self.seeded(layer, region, context, children);
                    self.emit(children, inner);
                    self.composite(layer, region, combined, Blend::Over, context);
                    return;
                }
                self.emit(children, context.layer(layer, region));
                if !self.written(layer) {
                    return;
                }
                let covers_target = region.extent == context.extent
                    && region.rect.x == context.origin[0]
                    && region.rect.y == context.origin[1];
                match covers_target {
                    true => self.draw(
                        PassKind::Fullscreen {
                            shader: ShaderId::LayerOver,
                            opacity: combined,
                        },
                        vec![layer],
                        context.target,
                    ),
                    false => self.composite(layer, region, combined, Blend::Over, context),
                }
            }
            Node::Effect {
                bounds,
                effect,
                children,
            } => self.effect(*bounds, effect, children, context),
        }
    }

    fn composite(
        &mut self,
        layer: TextureRef,
        region: PixelRegion,
        opacity: f32,
        blend: Blend,
        context: Context,
    ) {
        self.draw(
            PassKind::Images {
                instances: vec![ImageInstance {
                    source: layer,
                    bounds: context.local(region.rect),
                    texels: region.extent.bounds(),
                    radius: 0.0,
                    opacity,
                    clip: context.local_clip(),
                    clip_radius: 0.0,
                    blend,
                    linear: Linear2::IDENTITY,
                    mask: None,
                }],
            },
            vec![layer],
            context.target,
        );
    }

    fn clip_layer(
        &mut self,
        children: &[Node],
        region: PixelRegion,
        context: Context,
        needs_backdrop: bool,
    ) -> (Context, Blend) {
        let layer = self.graph.create(region.extent, TextureFormat::Rgba16Float);
        if context.behind.is_none() && (needs_backdrop || draws_subpixel_text(children)) {
            (
                self.seeded(layer, region, context, children),
                Blend::Replace,
            )
        } else {
            (context.layer(layer, region), Blend::Over)
        }
    }

    fn masked(&mut self, bounds: Rect, tiles: &[BlurMask], children: &[Node], context: Context) {
        let Some(clip) = clipped(bounds, context.clip) else {
            return;
        };
        let Some(region) = children_region(children, Some(clip), &context) else {
            return;
        };
        let (inner, blend) = self.clip_layer(children, region, context, false);
        let layer = inner.target;
        self.emit(
            children,
            Context {
                clip: Some(clip),
                ..inner
            },
        );
        if !self.written(layer) {
            return;
        }
        let shown: Vec<(BlurMask, Rect)> = tiles
            .iter()
            .filter_map(|tile| {
                intersect(tile.bounds, region.rect)?;
                Some((*tile, intersect(tile.bounds, clip)?))
            })
            .collect();
        if shown.is_empty() {
            return;
        }
        let instances = shown
            .iter()
            .map(|(tile, shown)| ImageInstance {
                source: layer,
                bounds: context.local(region.rect),
                texels: region.extent.bounds(),
                radius: 0.0,
                opacity: context.opacity,
                clip: Some(context.local(*shown)),
                clip_radius: 0.0,
                blend,
                linear: Linear2::IDENTITY,
                mask: Some(context.image_mask(*tile)),
            })
            .collect();
        self.draw(
            PassKind::Images { instances },
            std::iter::once(layer)
                .chain(
                    shown
                        .iter()
                        .map(|(tile, _)| TextureRef::Persistent(tile.source)),
                )
                .collect(),
            context.target,
        );
    }

    fn rounded_clip(&mut self, rect: Rect, radii: Radii, children: &[Node], context: Context) {
        let Some(bounded) = clipped(rect, context.clip) else {
            return;
        };
        let radius = radii.max();
        if radius <= BLUR_EPSILON
            || (bounded.x >= rect.x + radius && bounded.right() <= rect.right() - radius)
            || (bounded.y >= rect.y + radius && bounded.bottom() <= rect.bottom() - radius)
            || !reaches_corners(children, bounded, rect, radii)
        {
            return self.emit(
                children,
                Context {
                    clip: Some(bounded),
                    ..context
                },
            );
        }
        let split = corner_split(rect, radii, bounded)
            .filter(|split| backdrops_inside(children, Some(bounded), split.bands[1]));
        match split {
            Some(split) => {
                split.bands.into_iter().for_each(|band| {
                    if let Some(clip) = clipped(band, context.clip) {
                        self.emit(
                            children,
                            Context {
                                clip: Some(clip),
                                ..context
                            },
                        );
                    }
                });
                for (corner, radius) in split.corners {
                    if let Some(clip) = clipped(corner, context.clip) {
                        let part = Context {
                            clip: Some(clip),
                            ..context
                        };
                        if radius <= BLUR_EPSILON || !spills(children, Some(clip), rect, radii) {
                            self.emit(children, part);
                        } else {
                            self.rounded_layer(rect, Radii::uniform(radius), children, part);
                        }
                    }
                }
            }
            None => self.rounded_layer(rect, radii, children, context),
        }
    }

    fn rounded_layer(&mut self, rect: Rect, radii: Radii, children: &[Node], context: Context) {
        let Some(bounded) = clipped(rect, context.clip) else {
            return;
        };
        let Some(region) = children_region(children, Some(bounded), &context) else {
            return;
        };
        let (inner, blend) = self.clip_layer(
            children,
            region,
            context,
            reads_backdrop(children, Some(bounded)),
        );
        let layer = inner.target;
        self.emit(children, inner);
        if !self.written(layer) {
            return;
        }
        let instances = pieces(rect, radii, 1.0)
            .into_iter()
            .filter_map(|piece| {
                let shown = clipped(region.rect, piece.clip)?;
                Some(ImageInstance {
                    source: layer,
                    bounds: context.local(shown),
                    texels: inner.local(shown),
                    radius: 0.0,
                    opacity: context.opacity,
                    clip: Some(context.local(rect)),
                    clip_radius: piece.radius,
                    blend,
                    linear: Linear2::IDENTITY,
                    mask: None,
                })
            })
            .collect();
        self.draw(PassKind::Images { instances }, vec![layer], context.target);
    }

    fn seeded(
        &mut self,
        layer: TextureRef,
        region: PixelRegion,
        context: Context,
        children: &[Node],
    ) -> Context {
        let mut regions = Vec::new();
        backdrops(children, Some(region.rect), &mut regions);
        let local = context.local(region.rect);
        let mut seed = Pass::new(
            PassKind::Copy {
                sampling: CopySampling::Layer { backdrops: regions },
                source_origin: [local.x as u32, local.y as u32],
                dest_origin: [0, 0],
                size: region.extent,
            },
            vec![context.target],
            vec![layer],
        );
        seed.load = LoadOp::DontCare;
        self.graph.push(seed);
        Context {
            behind: None,
            ..context.layer(layer, region)
        }
    }

    fn generate(&mut self, spec: &CustomPassSpec, extent: Extent, output: TextureRef) {
        let mut spec = spec.clone();
        spec.bounds = extent.bounds();
        self.draw(PassKind::Custom(spec), Vec::new(), output);
    }

    fn effect(&mut self, bounds: Rect, effect: &Effect, children: &[Node], context: Context) {
        if matches!(effect, Effect::Blur(radius) if *radius <= BLUR_EPSILON) {
            return self.emit(children, context);
        }
        let Some(exact) = clipped(bounds, context.clip).and_then(|r| intersect(r, context.area()))
        else {
            return;
        };
        let Some(region) = pixel_region(exact) else {
            return;
        };
        if let (Effect::Custom(spec), true) = (effect, children.is_empty()) {
            let output = self.graph.create(region.extent, TextureFormat::Rgba16Float);
            self.generate(spec, region.extent, output);
            self.composite(output, region, context.opacity, Blend::Over, context);
            return;
        }
        let layer = self.graph.create(region.extent, TextureFormat::Rgba16Float);
        let inner = context.layer(layer, region);
        let behind = match effect {
            Effect::Custom(spec) if spec.isolate_backdrop => None,
            _ => inner.behind,
        };
        self.emit(
            children,
            Context {
                clip: Some(exact),
                behind,
                ..inner
            },
        );
        if !self.written(layer) {
            return;
        }
        match effect {
            Effect::Blur(radius) => {
                let local = region.extent.bounds();
                self.blurred(
                    layer,
                    local,
                    context.local(region.rect),
                    *radius,
                    depth_for(*radius, region.extent),
                    0.0,
                    None,
                    Blend::Over,
                    context,
                );
            }
            Effect::ColorMatrix(matrix) => {
                let output = self.graph.create(region.extent, TextureFormat::Rgba16Float);
                let mut pass = Pass::new(
                    PassKind::Filter {
                        shader: ShaderId::ColorMatrix,
                        params: FilterParams::color_matrix(region.extent.bounds(), *matrix),
                    },
                    vec![layer],
                    vec![output],
                );
                pass.load = crate::plan::LoadOp::DontCare;
                self.graph.push(pass);
                self.composite(output, region, context.opacity, Blend::Over, context);
            }
            Effect::Custom(spec) => {
                let output = self.graph.create(region.extent, TextureFormat::Rgba16Float);
                let mut spec = CustomPassSpec::clone(spec);
                spec.bounds = region.extent.bounds();
                self.draw(PassKind::Custom(spec), vec![layer], output);
                self.composite(output, region, context.opacity, Blend::Over, context);
            }
        }
    }

    fn emit_part(
        &mut self,
        nodes: &[Node],
        clear: Oklch,
        shown: Rect,
        region: PixelRegion,
        layer: TextureRef,
        surface: Context,
    ) {
        self.graph.draw_quad(
            layer,
            QuadInstance {
                bounds: region.extent.bounds(),
                radius: 0.0,
                border_width: 0.0,
                fill: clear,
                border_color: Oklch::TRANSPARENT,
                clip: None,
                gradient: None,
                opacity: 1.0,
                linear: Linear2::IDENTITY,
            },
        );
        self.emit(
            nodes,
            Context {
                behind: None,
                ..surface.layer(layer, region)
            },
        );
        self.composite(
            layer,
            region,
            1.0,
            Blend::Replace,
            Context {
                clip: Some(shown),
                ..surface
            },
        );
    }

    fn blurred_part(&self, shown: Rect, zone: Rect, radius: f32) -> Option<(Rect, BlurDepth)> {
        match self.scope {
            Scope::Frame => {
                let depth = depth_for(radius, pixel_region(shown)?.extent);
                Some((shown, depth))
            }
            Scope::Part => {
                let zone = pixel_region(intersect(zone, self.graph.extent.bounds())?)?;
                let depth = depth_for(radius, zone.extent);
                let shown = on_grid(pixel_region(shown)?.rect, zone.rect, depth.grid())?;
                Some((shown, depth))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn blurred(
        &mut self,
        source: TextureRef,
        region: Rect,
        placement: Rect,
        radius: f32,
        depth: BlurDepth,
        corner: f32,
        mask: Option<BlurMask>,
        blend: Blend,
        context: Context,
    ) {
        let output = blur_chain(
            &mut self.graph,
            BlurRequest {
                source,
                region,
                placement,
                radius,
                depth,
            },
        );
        self.draw(
            PassKind::Images {
                instances: vec![ImageInstance {
                    source: output.texture,
                    bounds: output.bounds,
                    texels: output.texels,
                    radius: corner,
                    opacity: context.opacity,
                    clip: context.local_clip(),
                    clip_radius: 0.0,
                    blend,
                    linear: Linear2::IDENTITY,
                    mask: mask.map(|mask| context.image_mask(mask)),
                }],
            },
            std::iter::once(output.texture)
                .chain(mask.map(|mask| TextureRef::Persistent(mask.source)))
                .collect(),
            context.target,
        );
    }

    fn leaf(&mut self, leaf: &Leaf, context: Context) {
        let opacity = context.opacity;
        let target = context.target;
        let clip = context.local_clip();
        match leaf {
            Leaf::Quad(quad, gradient, linear) => self.graph.draw_quad(
                target,
                QuadInstance {
                    bounds: context.local(quad.bounds),
                    radius: quad.radius,
                    border_width: quad.border_width,
                    fill: quad.fill,
                    border_color: quad.border_color,
                    clip,
                    gradient: gradient.map(|g| context.local_gradient(g)),
                    opacity,
                    linear: *linear,
                },
            ),
            Leaf::Shadow(shadow) => self.graph.draw_shadow(
                target,
                ShadowInstance {
                    bounds: context.local(shadow.bounds),
                    radius: shadow.radius,
                    offset: shadow.offset,
                    sigma: shadow.sigma,
                    spread: shadow.spread,
                    color: shadow.color,
                    clip,
                    opacity,
                    cast: shadow.cast,
                },
            ),
            Leaf::Glyphs(run) => self.graph.draw_coverage(
                target,
                run.atlas,
                run.glyphs.iter().map(|glyph| GlyphInstance {
                    bounds: context.local(glyph.bounds),
                    texels: glyph.texels,
                    color: glyph.color,
                    clip,
                    opacity,
                }),
                run.coverage,
                run.ink
                    .map(|ink| ink.translated(-context.origin[0], -context.origin[1])),
            ),
            Leaf::Slug(run) => self.graph.draw_slug(
                target,
                run.store,
                run.ink
                    .map(|ink| ink.translated(-context.origin[0], -context.origin[1])),
                run.shimmer.map(|s| s.offset_x(-context.origin[0])),
                run.glyphs.iter().map(|glyph| SlugInstance {
                    origin: [
                        glyph.origin[0] - context.origin[0],
                        glyph.origin[1] - context.origin[1],
                    ],
                    clip,
                    opacity: glyph.opacity * opacity,
                    ..*glyph
                }),
            ),
            Leaf::Image(image, linear) => self.draw(
                PassKind::Images {
                    instances: vec![ImageInstance {
                        source: TextureRef::Persistent(image.source),
                        bounds: context.local(image.bounds),
                        texels: image.texels,
                        radius: image.radius,
                        opacity,
                        clip,
                        clip_radius: 0.0,
                        blend: Blend::Over,
                        linear: *linear,
                        mask: None,
                    }],
                },
                vec![TextureRef::Persistent(image.source)],
                target,
            ),
            Leaf::Transformed {
                transform,
                region,
                children,
            } => {
                let placed = region.rect.transform(*transform);
                if clipped(placed, context.clip)
                    .and_then(|rect| intersect(rect, context.area()))
                    .is_none()
                {
                    return;
                }
                let layer = self.graph.create(region.extent, TextureFormat::Rgba16Float);
                match children.as_slice() {
                    [Node::Effect {
                        effect: Effect::Custom(spec),
                        children,
                        ..
                    }] if children.is_empty() => self.generate(spec, region.extent, layer),
                    _ => self.emit(
                        children,
                        Context {
                            clip: None,
                            behind: None,
                            ..context.layer(layer, *region)
                        },
                    ),
                }
                if self.written(layer) {
                    let center = transform.apply(region.rect.center());
                    let bounds = Rect {
                        x: center.x - region.rect.w * 0.5,
                        y: center.y - region.rect.h * 0.5,
                        ..region.rect
                    };
                    self.draw(
                        PassKind::Images {
                            instances: vec![ImageInstance {
                                source: layer,
                                bounds: context.local(bounds),
                                texels: region.extent.bounds(),
                                radius: 0.0,
                                opacity,
                                clip,
                                clip_radius: 0.0,
                                blend: Blend::Over,
                                linear: Linear2::of(*transform),
                                mask: None,
                            }],
                        },
                        vec![layer],
                        target,
                    );
                }
            }
            Leaf::Backdrop(blur) => {
                if blur.radius <= BLUR_EPSILON {
                    return;
                }
                let source = context.backdrop();
                let Some(zone) = clipped(blur.bounds, context.clip) else {
                    return;
                };
                let Some((visible, depth)) = intersect(zone, context.area())
                    .and_then(|r| intersect(r, source.area()))
                    .and_then(|shown| self.blurred_part(shown, zone, blur.radius))
                else {
                    return;
                };
                if !self.written(source.target) {
                    return;
                }
                self.blurred(
                    source.target,
                    Rect {
                        x: visible.x - source.origin[0],
                        y: visible.y - source.origin[1],
                        ..visible
                    },
                    context.local(visible),
                    blur.radius,
                    depth,
                    blur.corner_radius,
                    blur.mask,
                    Blend::Replace,
                    context,
                );
            }
        }
    }
}

pub const BLUR_EPSILON: f32 = 0.01;

pub fn plan_paint(
    extent: Extent,
    clear: Oklch,
    commands: &[PaintCommand],
) -> Result<FramePlan, PlanError> {
    plan_paint_with(extent, clear, commands, PlanLimits::default())
}

pub fn plan_paint_with(
    extent: Extent,
    clear: Oklch,
    commands: &[PaintCommand],
    limits: PlanLimits,
) -> Result<FramePlan, PlanError> {
    plan_repaint_parts(extent, clear, commands, &[], limits)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Repaint {
    pub shown: Rect,
    pub drawn: Rect,
}

impl Repaint {
    pub fn exactly(region: Rect) -> Self {
        Self {
            shown: region,
            drawn: region,
        }
    }

    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self {
            shown: self.shown.union(other.shown),
            drawn: self.drawn.union(other.drawn),
        }
    }
}

fn spatial_effects(nodes: &[Node], out: &mut Vec<Rect>) {
    for node in nodes {
        match node {
            Node::Leaf(_) => {}
            Node::Effect {
                bounds,
                effect,
                children,
            } => {
                if matches!(effect, Effect::Blur(_) | Effect::Custom(_)) {
                    out.push(*bounds);
                }
                spatial_effects(children, out);
            }
            Node::Clip(_, children)
            | Node::RoundedClip { children, .. }
            | Node::Masked { children, .. }
            | Node::Group(_, children) => spatial_effects(children, out),
        }
    }
}

fn around_effects(drawn: Rect, nodes: &[Node]) -> Rect {
    let mut effects = Vec::new();
    spatial_effects(nodes, &mut effects);
    let mut covered = drawn;
    while let Some(index) = effects.iter().position(|rect| covered.overlaps(*rect)) {
        covered = covered.union(effects.swap_remove(index));
    }
    covered
}

pub fn plan_repaint_parts(
    extent: Extent,
    clear: Oklch,
    commands: &[PaintCommand],
    parts: &[Repaint],
    limits: PlanLimits,
) -> Result<FramePlan, PlanError> {
    let tree = parse(commands)?;
    let surface = Context {
        clip: None,
        opacity: 1.0,
        target: TextureRef::Surface,
        origin: [0.0, 0.0],
        extent,
        behind: None,
    };
    let part = parts
        .iter()
        .copied()
        .reduce(Repaint::union)
        .filter(|repaint| repaint.drawn != repaint.shown)
        .and_then(|repaint| {
            let drawn = intersect(around_effects(repaint.drawn, &tree), extent.bounds())?;
            Some((intersect(repaint.shown, drawn)?, pixel_region(drawn)?))
        });
    let mut emitter = Emitter {
        graph: RenderGraph::new(extent, clear),
        scope: match part {
            Some(_) => Scope::Part,
            None => Scope::Frame,
        },
    };
    match part {
        None => emitter.emit(&tree, surface),
        Some((shown, region)) => {
            let layer = emitter
                .graph
                .create(region.extent, TextureFormat::Rgba16Float);
            emitter.emit_part(&tree, clear, shown, region, layer, surface);
        }
    }
    emitter.graph.plan(limits)
}
