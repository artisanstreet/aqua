use aqua_core::hash::FastMap;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use web_time::Instant as WallInstant;

use aqua_core::geometry::{snap_device_pixel, snap_device_stroke, CornerRadii, Rect};
use aqua_core::image::ImagePlacement;
use aqua_core::scene::{DisplayItem, HslTextColorMap, HslTextShimmer, ShadowLayer};
use aqua_core::{BackgroundPaint, Hsla, NodeId, Oklch, Point, RawId, Size, Transform2D};
use aqua_graph::{
    plan_repaint_parts, BackdropBlur, Coverage, Extent, FramePlan, Glyph, GlyphRun, Gradient,
    GradientQuad, GradientStop, Image, Linear2, PaintCommand, PlanError, PlanLimits, Quad, Repaint,
    Shadow, SlugInstance, SlugRun, SlugShimmer, TextInk, ToneCurve,
};
use aqua_media::atlas::{AtlasConfig, ImageKey, PageId, Placement, Slot, StreamBudget};
use aqua_media::reduce::{reduce, reduction_level};
use aqua_media::residency::{GlyphSlot, Residency, ResidencyConfig, VectorKey, VectorMode};
use aqua_media::upload::texture_handle;
use aqua_motion::CycleSet;
use aqua_protocol::{Instant, TextureRegion, UploadBatch};
use aqua_scene::Scene;
use aqua_text::layout::LaidOut;
use aqua_text::raster::{quantize_size, quantize_x, raster_key, Ink, TextBlend, SUBPIXEL_STEPS};
use aqua_text::residency::GlyphResolver;
use aqua_text::runs::RunId;
use aqua_text::slug::{SlugCache, SlugStore, StoreLookup, STORE_HANDLE};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_transport::{
    Breathing, LayerKey, LayerMotion, LowerContext, Lowered as Commands, MotionLayer, TrimRequest,
};

use super::affine::Affine;
use super::color;
use super::damage::{LastLowering, Motion};
use super::host::RenderStats;
use super::link::{whole_region, ExternalUpdate};
use super::mesh;
use super::shape::{self, Border, Fidelity, Paint, Radii, ShadowSpec, Sides};
use super::shape_motion::paints_motion;
use super::shown::Shown;
use super::span::{self, SpanCache};
use super::text::{ShimmerClocks, TextScope, TextStack};
use super::transition::{Phase, Settings, Transition};
use super::vector::{gradient_axis, VectorCache};

const MESH_TAG: u64 = 0xC000_0000_0000_0000;
const SLUG_TEXT_PX: f32 = 160.0;
const CULL_EDGE_PAD: f32 = 2.0;
const STILL_MARGIN_MICROS: u64 = 1_000;
const TEXT_OVERHANG_PAD: f32 = 6.0;
const TEXT_OVERHANG_RATIO: f32 = 0.15;
const RUN_CACHE_BYTES: usize = 512 << 10;
const PATH_STORE_HANDLE: aqua_graph::TextureHandle = aqua_graph::TextureHandle(0x00ff_fffd);

fn touch_curves(
    commands: &[PaintCommand],
    text: &mut SlugStore,
    paths: &mut SlugStore<u64>,
) -> bool {
    commands.iter().all(|command| match command {
        PaintCommand::Slug(run) if run.store == STORE_HANDLE => {
            run.glyphs.iter().all(|glyph| text.touch_index(glyph.glyph))
        }
        PaintCommand::Slug(run) if run.store == PATH_STORE_HANDLE => run
            .glyphs
            .iter()
            .all(|glyph| paths.touch_index(glyph.glyph)),
        PaintCommand::Linear { leaf, .. } => touch_curves(std::slice::from_ref(leaf), text, paths),
        PaintCommand::Transformed { commands, .. } => touch_curves(commands, text, paths),
        _ => true,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unsupported {
    VectorFailed,
    PathFailed,
    MeshTooLarge,
    MeshFailed,
    GlyphBudget,
    UnbalancedScope,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LowerReport {
    pub items: u32,
    pub commands: u32,
    pub glyphs: u32,
    pub curves: u32,
    pub cached_text_runs: u32,
    pub approximated: u32,
    pub visible_pending: u32,
    pub atlas_created: u32,
    pub atlas_upload_bytes: u64,
    pub glyph_rasterized: u32,
    pub slug_created: u32,
    pub slug_upload_bytes: u64,
    pub culled: u32,
    pub pulsing: bool,
    pub spinning: bool,
    pub shader_animation: bool,
    pub shape_animation: bool,
    pub moving_shapes: Vec<NodeId>,
    pub shimmering: bool,
    pub cpu_shimmer: bool,
    pub still_micros: Option<u64>,
    pub skipped: BTreeMap<Unsupported, u32>,
    pub motion: Motion,
}

impl LowerReport {
    #[must_use]
    pub fn last_lowering(&self) -> LastLowering<'_> {
        LastLowering {
            settled: self.visible_pending == 0,
            moving_shapes: &self.moving_shapes,
            lifted: &[],
            refreshed: &[],
            motion: self.motion,
        }
    }

    #[must_use]
    pub fn animated(&self) -> bool {
        self.pulsing || self.spinning || self.shader_animation || self.shape_animation
    }

    #[must_use]
    pub fn unsupported(&self) -> u32 {
        self.skipped.values().sum()
    }
}

#[derive(Debug)]
pub struct Lowered {
    pub uploads: UploadBatch,
    pub plan: FramePlan,
    pub report: LowerReport,
}

#[derive(Clone, Debug, Default)]
pub struct RecoverySignal {
    listened: Arc<AtomicBool>,
    lost: Arc<AtomicBool>,
}

impl RecoverySignal {
    #[must_use]
    pub fn listener(&self) -> Self {
        self.listened.store(true, Ordering::Release);
        self.clone()
    }

    pub fn textures_lost(&self) {
        self.lost.store(true, Ordering::Release);
    }

    fn consume(&self) -> bool {
        let lost = self.lost.swap(false, Ordering::AcqRel);
        lost || !self.listened.load(Ordering::Acquire)
    }
}

#[derive(Clone)]
struct RetainedImage {
    width: u32,
    height: u32,
    pixels: ImagePixels,
}

impl RetainedImage {
    fn patch(&mut self, region: TextureRegion, rgba: &[u8]) {
        let TextureRegion { x, y, extent } = region;
        assert!(
            x + extent.width <= self.width
                && y + extent.height <= self.height
                && rgba.len() as u64 == extent.texels() * 4,
            "invariant: {} bytes for {region:?} fit an image of {}x{}",
            rgba.len(),
            self.width,
            self.height,
        );
        if extent.is_empty() {
            return;
        }
        let stride = self.width as usize * 4;
        let row = extent.width as usize * 4;
        let start = y as usize * stride + x as usize * 4;
        let mut pixels = match &self.pixels {
            ImagePixels::Premultiplied(pixels) => Arc::clone(pixels),
            ImagePixels::Monochrome(image) => image.expand_arc(premultiply_pixel(&image.ink)),
        };
        Arc::make_mut(&mut pixels)[start..]
            .chunks_mut(stride)
            .zip(premultiply(rgba).chunks_exact(row))
            .for_each(|(shown, patch)| shown[..row].copy_from_slice(patch));
        self.pixels = ImagePixels::Premultiplied(pixels);
    }
}

#[derive(Clone)]
enum ImagePixels {
    Premultiplied(Arc<[u8]>),
    Monochrome(Arc<crate::images::MonochromeImage>),
}

impl ImagePixels {
    fn retain_rgba(
        width: u32,
        height: u32,
        rgba: &[u8],
        share: impl FnOnce() -> Arc<[u8]>,
    ) -> Self {
        let pixels = rgba.as_chunks::<4>().0;
        let ink = pixels.iter().find(|p| p[3] != 0).copied().unwrap_or([0; 4]);
        let color = premultiply_pixel(&ink);
        let mut monochrome = width.max(height) <= aqua_media::decode::MAX_IMAGE_DIM;
        let mut unchanged = true;
        for pixel in pixels {
            let premultiplied = premultiply_pixel(pixel);
            unchanged &= *pixel == premultiplied;
            monochrome &= pixel[3] == 0 || premultiplied == color;
            if !monochrome && !unchanged {
                return Self::Premultiplied(premultiply(rgba));
            }
        }
        if !monochrome {
            return Self::Premultiplied(share());
        }
        let mask = crate::images::MonochromeImage::from_fn(width, height, ink, |x, y| {
            pixels[(y * width + x) as usize][3] != 0
        })
        .expect(
            "invariant: a nonempty RGBA layer within the image dimensions fits a monochrome mask",
        );
        Self::Monochrome(Arc::new(mask))
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Premultiplied(pixels) => pixels.len(),
            Self::Monochrome(image) => image.bytes(),
        }
    }

    fn premultiplied(&self) -> Cow<'_, [u8]> {
        match self {
            Self::Premultiplied(pixels) => Cow::Borrowed(pixels),
            Self::Monochrome(image) => Cow::Owned(image.expand(premultiply_pixel(&image.ink))),
        }
    }
}

#[derive(Clone, Copy)]
struct PenY {
    relative: f32,
    bearing: i32,
}

impl PenY {
    fn top(self, base_y: f32) -> f32 {
        ((base_y + self.relative).round() as i32 - self.bearing) as f32
    }
}

struct GlyphBatch {
    page: PageId,
    ink: Option<TextInk>,
    glyphs: Vec<Glyph>,
    pens: Vec<PenY>,
}

struct RunEntry {
    signature: [u32; 11],
    laid: Arc<LaidOut>,
    stamp: span::Stamp,
    base: (f32, f32),
    commands: Vec<PaintCommand>,
    pens: Vec<Vec<PenY>>,
    pages: Vec<PageId>,
    glyphs: u32,
    curves: u32,
    bytes: usize,
}

#[derive(Default)]
struct RunCache {
    entries: FastMap<u64, RunEntry>,
    bytes: usize,
}

impl RunCache {
    fn insert(&mut self, run: u64, entry: RunEntry) {
        if entry.bytes > RUN_CACHE_BYTES {
            if let Some(previous) = self.entries.remove(&run) {
                self.bytes -= previous.bytes;
            }
            return;
        }
        if self.bytes + entry.bytes > RUN_CACHE_BYTES {
            self.clear();
        }
        self.bytes += entry.bytes;
        if let Some(old) = self.entries.insert(run, entry) {
            self.bytes -= old.bytes;
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }
}

const VOLATILE_FRAMES: u64 = 30;

const SEGMENT_ITEMS: usize = 24;

fn kind_name(item: &DisplayItem) -> &'static str {
    match item {
        DisplayItem::Rect { .. } => "Rect",
        DisplayItem::Quad { .. } => "Quad",
        DisplayItem::Text { .. } => "Text",
        DisplayItem::Image { .. } => "Image",
        DisplayItem::External { .. } => "External",
        DisplayItem::Vector { .. } => "Vector",
        DisplayItem::SvgMask { .. } => "SvgMask",
        DisplayItem::TransformedSvg { .. } => "TransformedSvg",
        DisplayItem::VectorPath { .. } => "VectorPath",
        DisplayItem::TriangleMesh { .. } => "TriangleMesh",
        DisplayItem::Shader { .. } => "Shader",
        DisplayItem::Shape { .. } => "Shape",
        DisplayItem::HslaShadow { .. } | DisplayItem::Shadow { .. } => "Shadow",
        DisplayItem::BackgroundPaint { .. } => "BackgroundPaint",
        DisplayItem::HslaBorder { .. } => "HslaBorder",
        DisplayItem::PushClip { .. } | DisplayItem::PushRoundedClip { .. } => "PushClip",
        DisplayItem::BackdropBlur { .. }
        | DisplayItem::BackdropBlurRounded { .. }
        | DisplayItem::BackdropBlurPath { .. } => "Backdrop",
        DisplayItem::PushContentBlur { .. } => "ContentBlur",
        _ => "scope",
    }
}

fn replaced(command: &PaintCommand, pens: &[PenY], dx: f32, base_y: f32) -> PaintCommand {
    match (command, pens) {
        (PaintCommand::Glyphs(run), pens) => PaintCommand::Glyphs(GlyphRun {
            ink: None,
            atlas: run.atlas,
            coverage: run.coverage,
            glyphs: run
                .glyphs
                .iter()
                .zip(pens)
                .map(|(glyph, pen)| Glyph {
                    bounds: Rect {
                        x: glyph.bounds.x + dx,
                        y: pen.top(base_y),
                        ..glyph.bounds
                    },
                    ..*glyph
                })
                .collect(),
        }),
        (PaintCommand::Image(image), [pen]) => PaintCommand::Image(Image {
            bounds: Rect {
                x: image.bounds.x + dx,
                y: pen.top(base_y),
                ..image.bounds
            },
            ..*image
        }),
        (other, _) => other.clone(),
    }
}

fn run_bytes(commands: &[PaintCommand]) -> usize {
    commands
        .iter()
        .map(|command| match command {
            PaintCommand::Glyphs(run) => {
                run.glyphs.len() * (std::mem::size_of::<Glyph>() + std::mem::size_of::<PenY>())
            }
            PaintCommand::Slug(run) => {
                run.glyphs.len() * std::mem::size_of::<SlugInstance>()
                    + std::mem::size_of::<PaintCommand>()
            }
            _ => std::mem::size_of::<PaintCommand>(),
        })
        .sum::<usize>()
        + std::mem::size_of::<RunEntry>()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Clip,
    Opacity,
    Blur,
}

struct Marks {
    pending: u32,
    approximated: u32,
    unsupported: u32,
    glyphs: u32,
    curves: u32,
    pulsing: bool,
}

struct Recording {
    id: aqua_core::NodeId,
    segment: bool,
    open: usize,
    depth: usize,
    starts: Vec<u32>,
    contexts: Vec<Option<span::Context>>,
    matching: Vec<u32>,
    pending_scopes: Vec<(u32, Nesting)>,
    broken: bool,
    tainted: bool,
    laid_start: usize,
    out_start: usize,
    paths_start: usize,
    images_start: usize,
    marks: Marks,
    environment: span::Environment,
    origin: (f32, f32),
    clip: Option<Rect>,
    stamp: span::Stamp,
}

impl Recording {
    fn seal_nested(&mut self, items: usize, before: u32, after: u32) {
        let first = self
            .starts
            .len()
            .checked_sub(items)
            .expect("invariant: a nested span's items are noted in every enclosing recording");
        for (offset, start) in self.starts[first..].iter_mut().enumerate() {
            *start = match offset {
                0 => before,
                _ => after,
            };
        }
        let last = self.starts.len() - 1;
        let interior = match self.matching[first] as usize == last {
            true => first + 1..last,
            false => first..last + 1,
        };
        self.contexts[interior.clone()].fill(None);
        for at in interior {
            let partner = std::mem::replace(&mut self.matching[at], span::NONE);
            if partner != span::NONE {
                self.matching[partner as usize] = span::NONE;
            }
        }
    }
}

struct Walk {
    recordings: Vec<Recording>,
    closed: bool,
    laid: Vec<(u64, Arc<LaidOut>)>,
    base: Affine,
    transforms: Vec<Affine>,
    open: Vec<Scope>,
    out: Vec<PaintCommand>,
    report: LowerReport,
    surface: Rect,
    now_secs: f64,
    reduced_motion: bool,
    pulses: Vec<Pulsing>,
    spins: Vec<Spinning>,
    collapsed: usize,
    item: (u32, u32),
    placement: Option<Transform2D>,
    cull: Option<Rect>,
    clips: Vec<Rect>,
    layer: Option<LayerBuild>,
    layers: Vec<MotionLayer>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ShaderClock {
    Running(f64),
    Frozen(f64),
}

impl ShaderClock {
    fn runs(self) -> bool {
        matches!(self, Self::Running(_))
    }

    fn seconds(self) -> f64 {
        match self {
            Self::Running(seconds) | Self::Frozen(seconds) => seconds,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Pulsing {
    Still,
    Breathing(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spinning {
    Still,
    Turning { start: usize },
}

struct LayerBuild {
    key: LayerKey,
    clip: Option<Rect>,
    corners: Vec<PaintCommand>,
    opacity: f32,
    reach: Rect,
    start: usize,
    motion: LayerMotion,
}

struct LayerFrame {
    left: f32,
    top: f32,
    extent: aqua_graph::Extent,
    clip: Option<[i32; 4]>,
}

impl LayerFrame {
    fn around(painted: Rect, clip: Option<Rect>) -> Option<Self> {
        let painted = painted.inflate(1.0);
        let left = painted.x.floor();
        let top = painted.y.floor();
        let right = painted.right().ceil();
        let bottom = painted.bottom().ceil();
        let visible = clip.map_or(painted, |clip| clip.intersect(painted));
        if visible.is_empty() || right <= left || bottom <= top {
            return None;
        }
        Some(Self {
            left,
            top,
            extent: aqua_graph::Extent {
                width: (right - left) as u32,
                height: (bottom - top) as u32,
            },
            clip: clip.map(|clip| {
                [
                    clip.x.floor() as i32,
                    clip.y.floor() as i32,
                    clip.right().ceil() as i32,
                    clip.bottom().ceil() as i32,
                ]
            }),
        })
    }

    fn layer(self, key: LayerKey, motion: LayerMotion, commands: Vec<PaintCommand>) -> MotionLayer {
        MotionLayer {
            key,
            origin: [self.left as i32, self.top as i32],
            extent: self.extent,
            clip: self.clip,
            motion,
            commands,
        }
    }
}

impl LayerBuild {
    fn finish(self, out: &mut Vec<PaintCommand>, surface: Rect) -> Option<MotionLayer> {
        let content = out.split_off(self.start);
        let frame = LayerFrame::around(self.reach, self.clip)?;
        if content.is_empty() || !self.reach.overlaps(surface) {
            return None;
        }
        let closes = self.corners.len();
        let mut commands = self.corners;
        if self.opacity < 1.0 {
            commands.push(PaintCommand::PushOpacity(self.opacity));
        }
        commands.extend(content);
        if self.opacity < 1.0 {
            commands.push(PaintCommand::PopOpacity);
        }
        commands.extend(std::iter::repeat_n(PaintCommand::PopClip, closes));
        lift_commands(
            &mut commands,
            Transform2D::translate(-frame.left, -frame.top),
        );
        let motion = match self.motion {
            LayerMotion::Turning { period_ms, center } => LayerMotion::Turning {
                period_ms,
                center: [center[0] - frame.left, center[1] - frame.top],
            },
            breathing => breathing,
        };
        Some(frame.layer(self.key, motion, commands))
    }
}

impl Walk {
    fn node(&self) -> NodeId {
        NodeId::from_raw(RawId {
            index: self.item.0,
            generation: self.item.1,
        })
    }

    fn layer_key(&self) -> LayerKey {
        LayerKey {
            index: self.item.0,
            generation: self.item.1,
        }
    }
}

fn placed_map(map: HslTextColorMap, at: Affine) -> HslTextColorMap {
    HslTextColorMap {
        bounds: at.rect(map.bounds),
        ..map
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Visibility {
    Shown,
    Culled,
    Clipped,
}

fn outside_region(rect: Rect, region: Rect, pad: f32) -> bool {
    rect.x - pad >= region.right()
        || region.x >= rect.right() + pad
        || rect.y - pad >= region.bottom()
        || region.y >= rect.bottom() + pad
}

impl Walk {
    fn seeded(parent: &Walk, context: &span::Context) -> Self {
        Self {
            recordings: Vec::new(),
            closed: false,
            laid: Vec::new(),
            base: parent.base,
            transforms: vec![Affine(context.affine)],
            open: match context.blurred {
                true => vec![Scope::Blur],
                false => Vec::new(),
            },
            out: Vec::new(),
            report: LowerReport::default(),
            surface: parent.surface,
            now_secs: parent.now_secs,
            reduced_motion: parent.reduced_motion,
            pulses: Vec::new(),
            spins: Vec::new(),
            collapsed: 0,
            item: (0, 0),
            placement: None,
            cull: None,
            clips: context.clip.into_iter().collect(),
            layer: None,
            layers: Vec::new(),
        }
    }

    fn visibility(&mut self, rect: Rect, reach: f32) -> Visibility {
        self.visibility_padded(rect, reach + CULL_EDGE_PAD)
    }

    fn visibility_padded(&mut self, rect: Rect, pad: f32) -> Visibility {
        if self.placement.is_some() || self.layer.is_some() || self.open.contains(&Scope::Blur) {
            return Visibility::Shown;
        }
        let outside =
            |region: Option<Rect>| region.is_some_and(|region| outside_region(rect, region, pad));
        let visibility = match (outside(self.clips.last().copied()), outside(self.cull)) {
            (true, _) => Visibility::Clipped,
            (false, true) => Visibility::Culled,
            (false, false) => Visibility::Shown,
        };
        if visibility != Visibility::Shown {
            self.report.culled += 1;
        }
        visibility
    }

    fn seen(&self) -> Rect {
        self.clips
            .last()
            .map_or(self.surface, |clip| clip.intersect(self.surface))
    }

    fn placed(&self, rect: Rect) -> Rect {
        self.placement.map_or(rect, |lift| rect.transform(lift))
    }

    fn off_surface(&self, rect: Rect) -> bool {
        let seen = self.seen();
        !self.open.contains(&Scope::Blur)
            && (seen.is_empty() || outside_region(self.placed(rect), seen, CULL_EDGE_PAD))
    }

    fn hidden(&mut self, rect: Rect, reach: f32) -> bool {
        self.visibility(rect, reach) != Visibility::Shown
    }

    fn hidden_exact(&mut self, rect: Rect) -> bool {
        self.visibility_padded(rect, 0.0) != Visibility::Shown
    }

    fn emit_box(
        &mut self,
        bounds: Rect,
        radii: Radii,
        paint: Option<Paint>,
        border: Option<Border>,
    ) -> Visibility {
        let visibility = self.visibility(bounds, 0.0);
        if visibility == Visibility::Shown {
            shape::emit_box(&mut self.out, bounds, radii, paint, border);
        }
        visibility
    }

    fn emit_pulsed_box(
        &mut self,
        bounds: Rect,
        radii: Radii,
        paint: Option<Paint>,
        border: Option<Border>,
    ) {
        let breathing = matches!(self.pulses.last(), Some(Pulsing::Breathing(_)));
        let start = self.out.len();
        let seen = match self.emit_box(bounds, radii, paint, border) {
            Visibility::Shown => {
                (start < self.out.len() || self.pulse_factor() == 0.0) && !self.off_surface(bounds)
            }
            Visibility::Culled => !self.off_surface(bounds),
            Visibility::Clipped => false,
        };
        if breathing && seen {
            self.report.pulsing = true;
        }
    }

    fn emit_shadow(&mut self, bounds: Rect, radii: Radii, spec: ShadowSpec) -> Fidelity {
        let reach = spec.sigma.abs() * 3.0 + spec.spread.abs() + spec.dx.abs().max(spec.dy.abs());
        match self.hidden(bounds, reach) {
            true => Fidelity::Exact,
            false => shape::emit_shadow(&mut self.out, bounds, radii, spec),
        }
    }

    fn at(&self) -> Affine {
        self.transforms.last().copied().unwrap_or(self.base)
    }

    fn open_clip(&mut self, rect: Rect) {
        let rect = self.placed(rect);
        let nested = self
            .clips
            .last()
            .map_or(rect, |outer| outer.intersect(rect));
        self.open.push(Scope::Clip);
        self.clips.push(nested);
    }

    fn close(&mut self, kind: Scope) -> bool {
        match self.open.last() {
            Some(top) if *top == kind => {
                self.open.pop();
                if kind == Scope::Clip {
                    self.clips.pop();
                }
                true
            }
            _ => false,
        }
    }

    fn skip(&mut self, reason: Unsupported) {
        *self.report.skipped.entry(reason).or_insert(0) += 1;
    }

    fn note(&mut self, fidelity: Fidelity) {
        if fidelity == Fidelity::Approximated {
            self.report.approximated += 1;
        }
    }

    fn pulse_factor(&self) -> f32 {
        match (self.layer.is_some(), self.pulses.last()) {
            (false, Some(Pulsing::Breathing(factor))) => *factor,
            _ => 1.0,
        }
    }
}

struct LiftCache {
    wanted: bool,
    revision: u64,
    struct_version: u64,
    has_motion: bool,
    motion_spans: Vec<(usize, usize)>,
    closed_reaches: Vec<(usize, Rect)>,
    covered_positions: Vec<usize>,
    scope_positions: Vec<usize>,
    transform_spans: Vec<(usize, aqua_core::geometry::Transform2D)>,
}

impl LiftCache {
    fn world_at(&self, position: usize) -> aqua_core::geometry::Transform2D {
        let idx = self.transform_spans.partition_point(|&(p, _)| p <= position);
        idx.checked_sub(1)
            .map_or(aqua_core::geometry::Transform2D::IDENTITY, |i| {
                self.transform_spans[i].1
            })
    }

    fn can_skip(&self, scene: &Scene, runs: &SharedRuns, dirty: &[usize]) -> bool {
        if !self.has_motion {
            return dirty.iter().all(|&pos| {
                scene.item_at(pos).is_some_and(|(_, item)| {
                    !matches!(
                        item,
                        DisplayItem::PushQuadPulse(_) | DisplayItem::PushSpin(_)
                    )
                })
            });
        }
        let mut ink = super::damage::InkCache::new(runs);
        for &pos in dirty {
            let Some((_, item)) = scene.item_at(pos) else {
                return false;
            };
            if super::lift::is_lift_scope(item) || self.scope_positions.binary_search(&pos).is_ok()
            {
                return false;
            }
            if self
                .motion_spans
                .iter()
                .any(|&(start, end)| pos >= start && pos <= end)
            {
                return false;
            }
            if self.covered_positions.binary_search(&pos).is_ok() {
                return false;
            }
            if let Some(bounds) = super::lift::painted_bounds_of(item, &mut |id| ink.get(id)) {
                let painted = super::damage::transformed(bounds, self.world_at(pos));
                if self
                    .closed_reaches
                    .iter()
                    .any(|&(close_pos, reach)| pos > close_pos && !painted.intersect(reach).is_empty())
                {
                    return false;
                }
            }
        }
        true
    }
}

pub struct Lowering {
    fonts: SharedFonts,
    runs: SharedRuns,
    residency: Residency,
    resolver: GlyphResolver,
    #[cfg(windows)]
    text_window: Option<isize>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    desktop_text: aqua_protocol::prefs::DesktopText,
    slug_cache: SlugCache,
    slug_store: SlugStore,
    path_store: SlugStore<u64>,
    shapes: super::shape_motion::Shapes,
    shader_time: Option<Instant>,
    motion_paused_at: f64,
    glyph_inserts: u64,
    retained: HashMap<u64, RetainedImage>,
    meshes: HashMap<u64, ImageKey>,
    path_keys: Vec<VectorKey>,
    path_keys_now: Vec<VectorKey>,
    images_now: Vec<u64>,
    refreshed: Vec<u64>,
    reduced: HashMap<u64, Vec<ImageKey>>,
    vectors: VectorCache,
    text: TextStack,
    run_cache: RunCache,
    shimmer: ShimmerClocks,
    pulse_cycles: CycleSet<(u32, u32)>,
    externals: Option<Receiver<ExternalUpdate>>,
    recovery: RecoverySignal,
    stats: Option<Arc<RenderStats>>,
    report_pages: u32,
    clear: Oklch,
    last_now: Instant,
    last_report: LowerReport,
    repaints: Vec<Repaint>,
    shown: Shown,
    frame_region: Option<Rect>,
    spare_commands: Vec<PaintCommand>,
    begun: Option<Pending>,
    transition: Option<Transition>,
    spans: SpanCache,
    span_replays: u64,
    span_rejects: [u32; 8],
    span_misses: [u32; 10],
    span_trace: Vec<String>,
    volatile_spans: HashMap<aqua_core::NodeId, (u64, usize)>,
    span_frame: u64,
    slug_generation: u64,
    diag_seen: FastMap<aqua_core::NodeId, u64>,
    lift_pulses: bool,
    liftable: HashMap<LayerKey, super::lift::Lifted>,
    lift_cache: Option<LiftCache>,
    layers: Vec<MotionLayer>,
    shimmer_cache: Option<ShimmerKey>,
    reduced_motion: bool,
}

struct ShimmerKey {
    scene: u64,
    size: Size,
    scale: f32,
    repaints: Vec<Repaint>,
    fonts: u64,
}

fn residency_config() -> ResidencyConfig {
    ResidencyConfig {
        masks: AtlasConfig::glyphs(),
        colors: AtlasConfig::images(),
        stream: StreamBudget {
            bytes_per_frame: u64::MAX,
        },
        ..ResidencyConfig::default()
    }
}

fn premultiply_pixel(pixel: &[u8; 4]) -> [u8; 4] {
    let alpha = u16::from(pixel[3]);
    let scale = |channel: u8| ((u16::from(channel) * alpha + 127) / 255) as u8;
    [scale(pixel[0]), scale(pixel[1]), scale(pixel[2]), pixel[3]]
}

fn premultiply(rgba: &[u8]) -> Arc<[u8]> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .flat_map(premultiply_pixel)
        .collect::<Vec<u8>>()
        .into()
}

fn texel_rect(placement: &Placement, source: Rect) -> Rect {
    Rect {
        x: placement.x as f32 + source.x * placement.width as f32,
        y: placement.y as f32 + source.y * placement.height as f32,
        w: source.w * placement.width as f32,
        h: source.h * placement.height as f32,
    }
}

fn physical_extent(size: Size, scale: f32) -> Extent {
    Extent {
        width: (size.w * scale).round().max(1.0) as u32,
        height: (size.h * scale).round().max(1.0) as u32,
    }
}

fn snapped(rect: Rect) -> Rect {
    let left = snap_device_pixel(rect.x, 1.0);
    let top = snap_device_pixel(rect.y, 1.0);
    let right = snap_device_pixel(rect.right(), 1.0).max(left);
    let bottom = snap_device_pixel(rect.bottom(), 1.0).max(top);
    Rect::from_edges(left, top, right, bottom)
}

fn outward(rect: Rect) -> Rect {
    Rect::from_edges(
        rect.x.floor(),
        rect.y.floor(),
        rect.right().ceil(),
        rect.bottom().ceil(),
    )
}

fn with_factor(color: Oklch, factor: f32) -> Oklch {
    match factor >= 1.0 {
        true => color,
        false => color.with_alpha(color.alpha * factor),
    }
}

fn scale_paint(paint: Paint, factor: f32) -> Paint {
    match paint {
        Paint::Solid(color) => Paint::Solid(with_factor(color, factor)),
        Paint::Gradient(gradient) => Paint::Gradient(Gradient {
            stops: gradient.stops.map(|stop| GradientStop {
                offset: stop.offset,
                color: with_factor(stop.color, factor),
            }),
            ..gradient
        }),
    }
}

fn hsla_oklch(color: Hsla) -> Oklch {
    color::oklch(color::hsla(color))
}

fn background_paint(background: BackgroundPaint, bounds: Rect) -> Paint {
    match background {
        BackgroundPaint::Solid(solid) => Paint::Solid(hsla_oklch(solid)),
        BackgroundPaint::LinearGradient { angle, stops, .. } => {
            let (start, end) = gradient_axis(bounds, angle);
            Paint::Gradient(Gradient {
                start: [start.x, start.y],
                end: [end.x, end.y],
                stops: stops.map(|stop| GradientStop {
                    offset: stop.percentage,
                    color: hsla_oklch(stop.color),
                }),
            })
        }
    }
}

fn border_sides(widths: aqua_core::Insets, scale: f32) -> Sides {
    Sides {
        top: snap_device_stroke(widths.top, scale),
        right: snap_device_stroke(widths.right, scale),
        bottom: snap_device_stroke(widths.bottom, scale),
        left: snap_device_stroke(widths.left, scale),
    }
}

fn shadow_spec(layer: &ShadowLayer, color: Oklch, scale: f32) -> ShadowSpec {
    ShadowSpec {
        dx: layer.dx * scale,
        dy: layer.dy * scale,
        sigma: layer.blur.max(0.0) * scale * 0.5,
        spread: layer.spread * scale,
        color,
        inset: layer.inset,
    }
}

fn path_style_label(path: &aqua_core::vector::VectorPath) -> &'static str {
    use aqua_core::vector::PathPaint;
    match (&path.style, &path.background) {
        (PathPaint::Fill { .. }, aqua_core::BackgroundPaint::Solid(_)) => "fill_solid",
        (PathPaint::Fill { .. }, _) => "fill_gradient",
        (_, aqua_core::BackgroundPaint::Solid(_)) => "stroke_solid",
        _ => "stroke_gradient",
    }
}

fn full_source() -> Rect {
    Rect {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    }
}

fn push_image(
    out: &mut Vec<PaintCommand>,
    placement: &Placement,
    bounds: Rect,
    source: Rect,
    opacity: f32,
    radius: f32,
) {
    let wrap = opacity < 1.0;
    if wrap {
        out.push(PaintCommand::PushOpacity(opacity.clamp(0.0, 1.0)));
    }
    out.push(PaintCommand::Image(Image {
        source: texture_handle(placement.page),
        bounds,
        texels: texel_rect(placement, source),
        radius,
    }));
    if wrap {
        out.push(PaintCommand::PopOpacity);
    }
}

fn image_key(layer: u64, image: &RetainedImage) -> ImageKey {
    ImageKey {
        asset: layer,
        frame: 0,
        width: image.width,
        height: image.height,
    }
}

impl Lowering {
    pub fn new(fonts: SharedFonts, runs: SharedRuns) -> Self {
        Self {
            fonts,
            runs,
            residency: Residency::new(residency_config()),
            resolver: GlyphResolver::native(),
            #[cfg(windows)]
            text_window: None,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            desktop_text: aqua_protocol::prefs::DesktopText::default(),
            slug_cache: SlugCache::new(),
            slug_store: SlugStore::new(),
            path_store: SlugStore::with_budget(8 << 20),
            shapes: super::shape_motion::Shapes::default(),
            shader_time: None,
            glyph_inserts: 0,
            retained: HashMap::new(),
            meshes: HashMap::new(),
            path_keys: Vec::new(),
            path_keys_now: Vec::new(),
            images_now: Vec::new(),
            refreshed: Vec::new(),
            reduced: HashMap::new(),
            vectors: VectorCache::default(),
            text: TextStack::default(),
            run_cache: RunCache::default(),
            shimmer: ShimmerClocks::default(),
            pulse_cycles: CycleSet::new(),
            externals: None,
            recovery: RecoverySignal::default(),
            stats: None,
            report_pages: 0,
            clear: Oklch::TRANSPARENT,
            last_now: Instant::ZERO,
            last_report: LowerReport::default(),
            repaints: Vec::new(),
            shown: Shown::Unknown,
            frame_region: None,
            spare_commands: Vec::new(),
            begun: None,
            transition: None,
            spans: SpanCache::default(),
            span_replays: 0,
            span_rejects: [0; 8],
            span_misses: [0; 10],
            span_trace: Vec::new(),
            volatile_spans: HashMap::new(),
            span_frame: 0,
            slug_generation: 0,
            diag_seen: FastMap::default(),
            lift_pulses: false,
            liftable: HashMap::new(),
            lift_cache: None,
            layers: Vec::new(),
            shimmer_cache: None,
            reduced_motion: false,
            motion_paused_at: 0.0,
        }
    }

    #[must_use]
    pub fn with_reduced_motion(mut self, reduced: bool) -> Self {
        self.reduced_motion = reduced;
        self
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        if self.reduced_motion != reduced {
            self.reduced_motion = reduced;
            self.forget_shown();
            self.motion_paused_at = self.last_now.as_secs_f64();
            self.shimmer_cache = None;
            self.lift_cache = None;
            self.spans.clear();
            if reduced {
                self.transition = None;
                self.begun = None;
            }
        }
    }

    fn shader_clock(&self, now: f64) -> ShaderClock {
        match (self.shader_time, self.reduced_motion) {
            (Some(frozen), _) => ShaderClock::Frozen(frozen.as_secs_f64()),
            (None, true) => ShaderClock::Frozen(self.motion_paused_at),
            (None, false) => ShaderClock::Running(now),
        }
    }

    #[must_use]
    pub fn with_frozen_shaders(mut self, now: Instant) -> Self {
        self.shader_time = Some(now);
        self
    }

    pub fn with_clear(mut self, clear: Oklch) -> Self {
        self.clear = clear;
        self
    }

    #[must_use]
    pub fn with_externals(mut self, externals: Receiver<ExternalUpdate>) -> Self {
        self.externals = Some(externals);
        self
    }

    #[must_use]
    pub fn with_stats(mut self, stats: Arc<RenderStats>) -> Self {
        self.stats = Some(stats);
        self
    }

    #[must_use]
    pub fn with_recovery(mut self, signal: RecoverySignal) -> Self {
        self.recovery = signal;
        self
    }

    #[must_use]
    pub fn clear_color(&self) -> Oklch {
        self.clear
    }

    #[must_use]
    pub fn last_report(&self) -> &LowerReport {
        &self.last_report
    }

    pub fn register_image(&mut self, layer: u64, width: u32, height: u32, rgba: &[u8]) {
        self.register_rgba(layer, width, height, rgba, || Arc::from(rgba));
    }

    fn register_rgba(
        &mut self,
        layer: u64,
        width: u32,
        height: u32,
        rgba: &[u8],
        share: impl FnOnce() -> Arc<[u8]>,
    ) {
        if width == 0 || height == 0 || rgba.len() != (width as usize) * (height as usize) * 4 {
            return;
        }
        self.retain_image(layer, || RetainedImage {
            width,
            height,
            pixels: ImagePixels::retain_rgba(width, height, rgba, share),
        });
    }

    fn patch_image(&mut self, layer: u64, region: TextureRegion, rgba: &[u8]) {
        let mut image = self
            .retained
            .get(&layer)
            .unwrap_or_else(|| panic!("invariant: layer {layer} is sent whole before its parts"))
            .clone();
        self.release_image(layer);
        image.patch(region, rgba);
        self.retained.insert(layer, image);
    }

    fn retain_image(&mut self, layer: u64, image: impl FnOnce() -> RetainedImage) {
        self.release_image(layer);
        self.retained.insert(layer, image());
    }

    pub fn release_image(&mut self, layer: u64) {
        let previous_epoch = self.residency.eviction_epoch();
        if let Some(image) = self.retained.remove(&layer) {
            self.residency.remove_image(&image_key(layer, &image));
        }
        self.reduced
            .remove(&layer)
            .into_iter()
            .flatten()
            .for_each(|key| {
                self.residency.remove_image(&key);
            });
        self.spans
            .retire_image(layer, previous_epoch, self.residency.eviction_epoch());
        if !self.refreshed.contains(&layer) {
            self.refreshed.push(layer);
        }
    }

    pub fn take_refreshed_images(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.refreshed)
    }

    #[must_use]
    pub fn refreshes_images(&self) -> bool {
        !self.refreshed.is_empty()
    }

    #[cfg(windows)]
    pub fn with_text_window(mut self, hwnd: isize) -> Self {
        self.text_window = Some(hwnd);
        self.resolver.refresh_window(hwnd);
        self
    }

    pub fn reset(&mut self) {
        self.resolver = GlyphResolver::native();
        #[cfg(windows)]
        if let Some(hwnd) = self.text_window {
            self.resolver.refresh_window(hwnd);
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        self.resolver.follow_desktop(self.desktop_text);
        self.reset_residency();
    }

    fn forget_shown(&mut self) {
        if self.transition.is_none() {
            self.shown.forget();
        }
    }

    fn reset_residency(&mut self) {
        self.forget_shown();
        self.shimmer_cache = None;
        self.residency = Residency::new(residency_config());
        self.slug_cache.clear();
        self.slug_store.reset();
        self.path_store.reset();
        self.shapes.clear();
        self.meshes.clear();
        self.reduced.clear();
        self.vectors.clear();
        self.run_cache.clear();
        self.spans.clear();
        self.volatile_spans.clear();
        self.slug_generation += 1;
    }

    pub fn trim(&mut self, idle_frames: u64) -> usize {
        self.spans.clear();
        self.residency.trim_idle(idle_frames)
    }

    #[must_use]
    pub fn span_replays(&self) -> u64 {
        self.span_replays
    }

    pub fn residency(&self) -> &Residency {
        &self.residency
    }

    pub fn lifted_pulses(&mut self, scene: &Scene) -> Vec<LayerKey> {
        self.refresh_lift(scene);
        self.liftable.keys().copied().collect()
    }

    fn refresh_lift(&mut self, scene: &Scene) {
        let wanted = !self.reduced_motion && self.lift_pulses && self.transition.is_none();
        let revision = scene.revision();
        let struct_version = scene.struct_version();
        if let Some(cache) = self.lift_cache.as_mut()
            && cache.wanted == wanted
        {
            if !wanted || cache.revision == revision {
                return;
            }
            if cache.struct_version == struct_version {
                let mut dirty = Vec::new();
                if scene.changed_since(cache.revision, |pos| dirty.push(pos)) {
                    dirty.sort_unstable();
                    dirty.dedup();
                    if cache.can_skip(scene, &self.runs, &dirty) {
                        cache.revision = revision;
                        return;
                    }
                }
            }
        }
        if !wanted {
            self.liftable.clear();
            self.lift_cache = Some(LiftCache {
                wanted: false,
                revision,
                struct_version,
                has_motion: false,
                motion_spans: Vec::new(),
                closed_reaches: Vec::new(),
                covered_positions: Vec::new(),
                scope_positions: Vec::new(),
                transform_spans: Vec::new(),
            });
            return;
        }
        let mut ink = super::damage::InkCache::new(&self.runs);
        let lift = super::lift::liftable_pulses(scene, &mut |run_id| ink.get(run_id));
        crate::profile::note(|| {
            let named = |position: usize| {
                scene
                    .item_at(position)
                    .map_or("gone", |(_, item)| kind_name(item))
            };
            let verdicts: Vec<String> = lift
                .verdicts
                .iter()
                .map(|(key, verdict)| {
                    let reason = match verdict {
                        super::lift::Verdict::Holds(at) => format!("holds {}", named(*at)),
                        super::lift::Verdict::Covered(at) => {
                            format!("covered by {}", named(*at))
                        }
                        other => format!("{other:?}"),
                    };
                    format!("{}:{} {reason}", key.index, key.generation)
                })
                .collect();
            format!("lift={verdicts:?}")
        });
        self.liftable = lift.lifted;
        self.lift_cache = Some(LiftCache {
            wanted: true,
            revision,
            struct_version,
            has_motion: lift.has_motion,
            motion_spans: lift.motion_spans,
            closed_reaches: lift.closed_reaches,
            covered_positions: lift.covered_positions,
            scope_positions: lift.scope_positions,
            transform_spans: lift.transform_spans,
        });
    }

    pub fn set_cull(&mut self, region: Option<Rect>) {
        self.set_repaints(region.map(Repaint::exactly).as_slice());
    }

    pub fn set_repaints(&mut self, parts: &[Repaint]) {
        self.repaints.clear();
        self.repaints.extend_from_slice(parts);
    }

    fn cull(&self) -> Option<Rect> {
        self.repaints
            .iter()
            .map(|repaint| repaint.drawn)
            .reduce(Rect::union)
    }

    pub fn at(&mut self, now: Instant) -> &mut Self {
        self.last_now = now;
        self
    }

    pub fn commands(
        &mut self,
        scene: &Scene,
        size: Size,
        scale: f32,
        now: Instant,
    ) -> (Vec<PaintCommand>, UploadBatch, LowerReport) {
        self.drain_externals();
        let started = WallInstant::now();
        self.last_now = now;
        self.span_trace.clear();
        self.images_now.clear();
        self.span_frame += 1;
        self.frame_region = self.cull();
        let mut buffer = std::mem::take(&mut self.spare_commands);
        buffer.clear();
        buffer.reserve(scene.len() * 2);
        self.residency.begin_frame();
        self.shimmer.begin_frame();
        self.pulse_cycles.begin_frame();
        self.shapes.begin_frame();
        self.text.clear();
        let extent = physical_extent(size, scale);
        let mut walk = Walk {
            recordings: Vec::new(),
            closed: false,
            laid: Vec::new(),
            base: Affine::device(scale),
            transforms: Vec::new(),
            open: Vec::new(),
            out: buffer,
            report: LowerReport {
                motion: match self.reduced_motion {
                    true => Motion::Reduced,
                    false => Motion::Animated,
                },
                ..LowerReport::default()
            },
            surface: Rect {
                x: 0.0,
                y: 0.0,
                w: extent.width as f32,
                h: extent.height as f32,
            },
            now_secs: now.as_secs_f64(),
            reduced_motion: self.reduced_motion,
            pulses: Vec::new(),
            spins: Vec::new(),
            collapsed: 0,
            item: (0, 0),
            placement: None,
            clips: Vec::new(),
            cull: match (self.begun.is_some(), self.transition.is_some()) {
                (false, false) => self.cull(),
                _ => None,
            },
            layer: None,
            layers: Vec::new(),
        };
        self.refresh_lift(scene);
        let profiled = crate::profile::enabled();
        let mut kinds: std::collections::BTreeMap<&'static str, (u32, u64)> = Default::default();
        if profiled {
            let mut changed: BTreeMap<&'static str, u32> = Default::default();
            let mut samples: Vec<String> = Vec::new();
            let mut now_seen: FastMap<aqua_core::NodeId, u64> = FastMap::default();
            for (index, (id, item)) in scene.ordered().enumerate() {
                let revision = scene.item_revision(id).unwrap_or(0);
                now_seen.insert(id, revision);
                if self.diag_seen.get(&id) != Some(&revision) {
                    *changed.entry(kind_name(item)).or_insert(0) += 1;
                    if samples.len() < 8 && kind_name(item) != "scope" {
                        let text = format!("{item:?}");
                        samples.push(format!(
                            "{index}:{}",
                            text.chars().take(110).collect::<String>()
                        ));
                    }
                }
            }
            self.diag_seen = now_seen;
            crate::profile::note(|| format!("diag_changed={changed:?} diag_samples={samples:?}"));
        }
        let loop_started = WallInstant::now();
        let total = scene.len();
        let mut position = 0;
        let mut replayed = 0u32;
        let mut hold_until = 0usize;
        let mut emitted_ranges: Vec<(usize, usize)> = Vec::new();
        let mut recorded = 0u32;
        while position < total {
            let Some((id, item)) = scene.item_at(position) else {
                break;
            };
            let transform = match item {
                DisplayItem::PushTransform(local) => Some(local),
                _ => None,
            };
            let mut segment_start =
                transform.is_none() && position >= hold_until && self.at_baseline(&walk);
            if segment_start
                && let Some((seen, len)) = self.volatile_spans.get(&id).copied()
                && self.span_frame - seen < VOLATILE_FRAMES
            {
                hold_until = position + len + 1;
                segment_start = false;
            }
            if transform.is_some() || segment_start {
                let before = walk.out.len() as u32;
                if let Some(close) = self.replay_span(scene, position, id, transform, &mut walk) {
                    replayed += 1;
                    let after = walk.out.len() as u32;
                    for recording in walk.recordings.iter_mut() {
                        recording.starts.push(before);
                        recording.contexts.push(None);
                        recording.matching.push(span::NONE);
                        for _ in position + 1..=close {
                            recording.starts.push(after);
                            recording.contexts.push(None);
                            recording.matching.push(span::NONE);
                        }
                    }
                    position = close + 1;
                    continue;
                }
                if self.begin_span(position, id, transform, &mut walk) {
                    recorded += 1;
                }
            }
            if profiled {
                match emitted_ranges.last_mut() {
                    Some((_, end)) if *end + 1 == position => *end = position,
                    _ => emitted_ranges.push((position, position)),
                }
            }
            self.note_item(item, &mut walk);
            walk.report.items += 1;
            walk.item = (id.raw().index, id.raw().generation);
            if taints_span(item) {
                walk.recordings
                    .iter_mut()
                    .for_each(|recording| recording.tainted = true);
            }
            match profiled {
                true => {
                    let item_started = WallInstant::now();
                    self.emit(item, &mut walk);
                    let spent = item_started.elapsed().as_nanos() as u64;
                    let slot = kinds.entry(kind_name(item)).or_insert((0, 0));
                    slot.0 += 1;
                    slot.1 += spent;
                }
                false => self.emit(item, &mut walk),
            }
            if walk.closed {
                walk.closed = false;
                self.finish_span(scene, position, &mut walk);
            } else if walk.recordings.last().is_some_and(|recording| {
                recording.segment && position + 1 - recording.open >= SEGMENT_ITEMS
            }) && self.at_baseline_inside(&walk)
            {
                self.finish_span(scene, position, &mut walk);
            }
            position += 1;
        }
        walk.recordings.clear();
        self.layers = std::mem::take(&mut walk.layers);
        let loop_us = loop_started.elapsed().as_micros();
        while let Some(kind) = walk.open.pop() {
            walk.out.push(match kind {
                Scope::Clip => PaintCommand::PopClip,
                Scope::Opacity => PaintCommand::PopOpacity,
                Scope::Blur => PaintCommand::PopContentBlur,
            });
        }
        walk.report.shimmering = !self.reduced_motion && self.shimmer.active();
        walk.report.still_micros = self
            .shimmer
            .hold()
            .map(|seconds| (seconds * 1.0e6).ceil() as u64 + STILL_MARGIN_MICROS);
        self.shimmer.end_frame();
        self.pulse_cycles.end_frame();
        self.shapes.end_frame();
        self.adopt_previous(&walk.out, now);
        if self.transition.is_some() {
            let replaced = self.shown.repaint(walk.out.clone());
            self.recycle(replaced);
        }
        if let Some(region) = self.cull() {
            walk.report.culled += super::cull::cull(&mut walk.out, &[region]);
            if let Some(stats) = &self.stats {
                stats
                    .culled_commands
                    .fetch_add(u64::from(walk.report.culled), Ordering::Relaxed);
            }
        }
        crate::profile::note(|| {
            let mut top: Vec<_> = kinds.iter().collect();
            top.sort_by_key(|(_, (_, spent))| std::cmp::Reverse(*spent));
            let top: Vec<String> = top
                .iter()
                .take(6)
                .map(|(name, (count, spent))| format!("{name}:{count}:{}us", spent / 1000))
                .collect();
            let kinds = match profiled {
                true => format!("walk_kinds=[{}] ", top.join(",")),
                false => String::new(),
            };
            format!(
                "{kinds}walk_items={} walk_culled={} text_cached={} walk_us={} loop_us={loop_us} pre_us={} spans=replayed:{replayed},recorded:{recorded},cached:{},rejects:{:?},misses:{:?}",
                walk.report.items,
                walk.report.culled,
                walk.report.cached_text_runs,
                started.elapsed().as_micros(),
                loop_started.duration_since(started).as_micros(),
                self.spans.len(),
                self.span_rejects,
                self.span_misses
            )
        });
        if profiled {
            crate::profile::note(|| {
                format!(
                    "span_trace={:?} emitted_ranges={emitted_ranges:?}",
                    self.span_trace
                )
            });
        }
        walk.report.shimmering |= self.overlay_transition(&mut walk.out, walk.surface, now);
        walk.report.commands = walk.out.len() as u32;
        let inserts_before = self.glyph_inserts;
        self.retire_reshaped_paths();
        let updates = self.residency.finish_frame();
        walk.report.atlas_created = updates.created.len() as u32;
        walk.report.atlas_upload_bytes = updates.upload_bytes();
        let resident_now = self.residency.stats();
        self.glyph_inserts = resident_now.masks.inserts + resident_now.colors.inserts;
        walk.report.glyph_rasterized =
            (self.glyph_inserts - inserts_before.min(self.glyph_inserts)) as u32;
        let mut uploads = aqua_media::upload::upload_batch(updates);
        let mut slug_uploads = self.slug_store.uploads();
        let mut path_uploads = self.path_store.uploads();
        for upload in &mut path_uploads.textures {
            upload.handle = PATH_STORE_HANDLE;
        }
        slug_uploads.textures.extend(path_uploads.textures);
        for upload in &slug_uploads.textures {
            match &upload.op {
                aqua_protocol::TextureOp::Create { .. } => walk.report.slug_created += 1,
                aqua_protocol::TextureOp::Write { data, .. } => {
                    walk.report.slug_upload_bytes += data.len() as u64;
                }
                aqua_protocol::TextureOp::Release => {}
            }
        }
        uploads.textures.extend(slug_uploads.textures);
        let can_cache_shimmer = walk.report.shimmering
            && !walk.report.animated()
            && !walk.report.cpu_shimmer
            && walk.report.visible_pending == 0
            && !self.transition_active()
            && uploads.textures.is_empty();
        self.shimmer_cache = can_cache_shimmer.then(|| ShimmerKey {
            scene: scene.revision(),
            size,
            scale,
            repaints: self.repaints.clone(),
            fonts: self.fonts.revision(),
        });
        if let Some(stats) = &self.stats {
            record_lowering(stats, &walk.report, started.elapsed());
            let resident = self.residency.stats();
            let report_signature = resident.colors.pages
                + ((self.slug_store.resident_bytes() + self.path_store.resident_bytes()) / 16384)
                    as u32
                    * 64;
            if self.report_pages != report_signature && crate::mem_probe::memory_report_enabled() {
                self.report_pages = report_signature;
                eprintln!("aqua-atlas-pages: {:?}", self.residency.page_layouts());
                eprintln!("aqua-atlas-keys: {:?}", self.residency.page_keys());
                eprintln!(
                    "aqua-lowering-heap: slug_cache={} slug_store_cpu={} slug_store_gpu={} retained_vectors={} retained_images={} streaming={}",
                    self.slug_cache.heap_bytes(),
                    (self.slug_store.texel_count() + self.path_store.texel_count()) * 16,
                    self.slug_store.resident_bytes() + self.path_store.resident_bytes(),
                    resident.retained_source_bytes,
                    self.retained
                        .values()
                        .map(|image| image.pixels.bytes())
                        .sum::<usize>(),
                    resident.streaming_bytes,
                );
            }
            stats.slug_bytes.store(
                self.slug_store.resident_bytes() + self.path_store.resident_bytes(),
                Ordering::Relaxed,
            );
            stats
                .atlas_mask_bytes
                .store(resident.masks.resident_bytes, Ordering::Relaxed);
            stats
                .atlas_color_bytes
                .store(resident.colors.resident_bytes, Ordering::Relaxed);
            stats.atlas_pages.store(
                u64::from(resident.masks.pages + resident.colors.pages),
                Ordering::Relaxed,
            );
        }
        self.last_report = walk.report.clone();
        (walk.out, uploads, walk.report)
    }

    fn span_stamp(&self) -> span::Stamp {
        span::Stamp {
            epoch: self.residency.eviction_epoch(),
            fonts: self.fonts.revision(),
            slug: self
                .slug_store
                .evictions()
                .wrapping_add(self.path_store.evictions())
                .wrapping_add(self.slug_generation << 32),
        }
    }

    fn span_environment(walk: &Walk) -> span::Environment {
        let parent = walk.at().0;
        span::Environment {
            scale: walk.base.scale().to_bits(),
            surface: (walk.surface.w.to_bits(), walk.surface.h.to_bits()),
            clip: walk.clips.last().copied().map(span::clip_bits),
            open: walk.open.len(),
            blurred: walk.open.contains(&Scope::Blur),
            parent: [
                parent.a.to_bits(),
                parent.b.to_bits(),
                parent.c.to_bits(),
                parent.d.to_bits(),
            ],
        }
    }

    fn span_origin(&mut self, walk: &Walk, local: &Transform2D) -> Option<(f32, f32)> {
        let at = walk.at();
        let reasons = [
            walk.placement.is_some() || walk.collapsed > 0,
            walk.cull.is_some(),
            !walk.pulses.is_empty() || !walk.spins.is_empty(),
            !self.text.is_balanced(),
            self.transition.is_some() || self.begun.is_some(),
            !is_translation(local),
            at.0.b != 0.0 || at.0.c != 0.0,
        ];
        if let Some(index) = reasons.iter().position(|rejected| *rejected) {
            self.span_rejects[index] += 1;
            return None;
        }
        let next = snapped_nest(walk, at, local);
        (next.finite() && next.scale() > f32::EPSILON).then_some((next.0.tx, next.0.ty))
    }

    fn at_baseline(&self, walk: &Walk) -> bool {
        walk.recordings.is_empty() && self.at_baseline_inside(walk)
    }

    fn at_baseline_inside(&self, walk: &Walk) -> bool {
        walk.transforms.is_empty()
            && walk.open.is_empty()
            && walk.clips.is_empty()
            && walk.pulses.is_empty()
            && walk.spins.is_empty()
            && walk.collapsed == 0
            && walk.placement.is_none()
            && walk.cull.is_none()
            && self.text.is_balanced()
            && self.transition.is_none()
            && self.begun.is_none()
    }

    fn segment_origin(&self, walk: &Walk) -> Option<(f32, f32)> {
        self.at_baseline_inside(walk).then_some((0.0, 0.0))
    }

    fn item_context(&self, item: &DisplayItem, walk: &Walk) -> Option<span::Context> {
        (patch_start(item) && self.text.is_balanced() && walk.pulses.is_empty() && walk.spins.is_empty())
            .then(|| span::Context {
                affine: walk.at().0,
                clip: walk.clips.last().copied(),
                blurred: walk.open.contains(&Scope::Blur),
            })
    }

    fn note_item(&self, item: &DisplayItem, walk: &mut Walk) {
        if walk.recordings.is_empty() {
            return;
        }
        let start = walk.out.len() as u32;
        let context = self.item_context(item, walk);
        let kind = scope_kind(item);
        let inflated = walk.recordings.iter().any(|recording| !recording.segment);
        for recording in walk.recordings.iter_mut() {
            let index = recording.starts.len() as u32;
            recording.starts.push(start);
            recording
                .contexts
                .push(match recording.segment && inflated {
                    true => None,
                    false => context,
                });
            recording.matching.push(span::NONE);
            match kind {
                ScopeKind::Leaf => {}
                ScopeKind::Open(kind) => recording.pending_scopes.push((index, kind)),
                ScopeKind::Close(kind) => match recording.pending_scopes.pop() {
                    Some((open, opened)) if opened == kind => {
                        recording.matching[open as usize] = index;
                        recording.matching[index as usize] = open;
                    }
                    _ => recording.broken = true,
                },
            }
        }
    }

    fn patch_units(
        &self,
        scene: &Scene,
        id: aqua_core::NodeId,
        position: usize,
        dirty: &[usize],
    ) -> Option<Vec<(usize, usize)>> {
        let entry = self.spans.get(id)?;
        let mut units: Vec<(usize, usize)> = Vec::new();
        for at in dirty {
            let relative = at - position;
            let (_, item) = scene.item_at(*at)?;
            let partner = *entry.matching.get(relative)?;
            let unit = match (scope_kind(item), partner) {
                (ScopeKind::Leaf, _) => (relative, relative),
                (ScopeKind::Open(_), partner) if partner != span::NONE => {
                    (relative, partner as usize)
                }
                (ScopeKind::Close(_), partner) if partner != span::NONE => {
                    (partner as usize, relative)
                }
                _ => return None,
            };
            units.push(unit);
        }
        units.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for unit in units {
            match merged.last() {
                Some(last) if unit.1 <= last.1 => {}
                Some(last) if unit.0 <= last.1 => return None,
                _ => merged.push(unit),
            }
        }
        for (first, last) in &merged {
            entry.contexts.get(*first).copied().flatten()?;
            for relative in *first..=*last {
                let (_, item) = scene.item_at(position + relative)?;
                patchable(item).then_some(())?;
            }
        }
        Some(merged)
    }

    fn fresh_units(
        &mut self,
        scene: &Scene,
        id: aqua_core::NodeId,
        position: usize,
        dirty: &[usize],
        shift: (f32, f32),
        walk: &Walk,
    ) -> Option<Vec<span::Unit>> {
        let units = self.patch_units(scene, id, position, dirty)?;
        let contexts: Vec<span::Context> = {
            let entry = self.spans.get(id)?;
            units
                .iter()
                .map(|(first, _)| entry.contexts[*first])
                .collect::<Option<Vec<_>>>()?
        };
        let mut fresh = Vec::with_capacity(units.len());
        for ((first, last), context) in units.into_iter().zip(contexts) {
            let moved = span::Context {
                affine: Transform2D {
                    tx: context.affine.tx + shift.0,
                    ty: context.affine.ty + shift.1,
                    ..context.affine
                },
                clip: context.clip.map(|clip| clip.translate(shift.0, shift.1)),
                blurred: context.blurred,
            };
            let mut temporary = Walk::seeded(walk, &moved);
            let (depth, clips, open) = (
                temporary.transforms.len(),
                temporary.clips.len(),
                temporary.open.len(),
            );
            for relative in first..=last {
                let (_, item) = scene.item_at(position + relative)?;
                self.emit(item, &mut temporary);
            }
            let clean = temporary.report.visible_pending == 0
                && temporary.report.approximated == 0
                && temporary.report.unsupported() == 0
                && !temporary.report.animated()
                && temporary.transforms.len() == depth
                && temporary.clips.len() == clips
                && temporary.open.len() == open;
            if !clean {
                return None;
            }
            fresh.push(span::Unit {
                first,
                last,
                commands: temporary.out,
            });
        }
        (self.span_stamp() == self.spans.get(id)?.stamp).then_some(fresh)
    }

    fn replay_span(
        &mut self,
        scene: &Scene,
        position: usize,
        id: aqua_core::NodeId,
        local: Option<&Transform2D>,
        walk: &mut Walk,
    ) -> Option<usize> {
        if self.spans.is_empty() {
            return None;
        }
        let origin = match local {
            Some(local) => self.span_origin(walk, local)?,
            None => self.segment_origin(walk)?,
        };
        let Some(entry) = self.spans.get(id) else {
            self.span_misses[0] += 1;
            return None;
        };
        if !touch_curves(&entry.commands, &mut self.slug_store, &mut self.path_store) {
            return None;
        }
        let (dx, dy) = (origin.0 - entry.origin.0, origin.1 - entry.origin.1);
        let whole = (dx - dx.round()).abs() < 1.0e-2 && (dy - dy.round()).abs() < 1.0e-2;
        let (dx, dy) = (dx.round(), dy.round());
        let close = position + entry.len;
        let intact = scene
            .indices(position, close + 1)
            .is_some_and(|ids| ids == entry.ids.as_slice());
        let valid = whole
            && intact
            && close < scene.len()
            && entry.environment == Self::span_environment(walk)
            && entry.stamp == self.span_stamp()
            && dx.abs() <= span::SLACK
            && dy.abs() <= span::SLACK;
        if !valid {
            let env = entry.environment == Self::span_environment(walk);
            let flags = [
                !whole,
                !intact,
                !env,
                entry.stamp != self.span_stamp(),
                dx.abs() > span::SLACK || dy.abs() > span::SLACK,
            ];
            for (i, f) in flags.iter().enumerate() {
                if *f {
                    self.span_misses[1 + i] += 1;
                }
            }
            if crate::profile::enabled() {
                self.span_trace.push(format!("invalid@{position}+{} segment={} flags={flags:?} d=({dx},{dy}) raw=({},{}) org=({},{}) local={:?} at=({},{})", entry.len, local.is_none(), origin.0 - entry.origin.0, origin.1 - entry.origin.1, origin.0, origin.1, local.map(|l| (l.tx, l.ty)), walk.at().0.tx, walk.at().0.ty));
            }
            self.spans.remove(id);
            return None;
        }
        let mut dirty: Vec<usize> = Vec::new();
        let revision = entry.revision;
        let first = position + usize::from(local.is_some());
        let reaches = scene.changed_since(revision, |at| {
            if at >= first && at <= close {
                dirty.push(at);
            }
        });
        if !reaches {
            self.span_misses[6] += 1;
            return None;
        }
        dirty.sort_unstable();
        dirty.dedup();
        let units = match dirty.is_empty() {
            true => Vec::new(),
            false => match self.fresh_units(scene, id, position, &dirty, (dx, dy), walk) {
                Some(units) => units,
                None => {
                    self.span_misses[7] += 1;
                    self.volatile_spans
                        .insert(id, (self.span_frame, close - position));
                    if crate::profile::enabled() {
                        let kinds: Vec<&'static str> = dirty
                            .iter()
                            .take(4)
                            .filter_map(|at| scene.item_at(*at).map(|(_, item)| kind_name(item)))
                            .collect();
                        self.span_trace.push(format!(
                            "patchfail@{position}+{} dirty={} kinds={kinds:?}",
                            close - position,
                            dirty.len()
                        ));
                    }
                    return None;
                }
            },
        };
        let entry = self.spans.get_mut(id)?;
        let current = {
            let guard = self.runs.lock();
            entry.laid.iter().all(|(run, laid)| {
                guard
                    .resolve(RunId(*run))
                    .and_then(|handle| handle.layout.laid_out_shared())
                    .is_some_and(|now| Arc::ptr_eq(&now, laid))
            })
        };
        if !current {
            self.span_misses[8] += 1;
            return None;
        }
        let region = walk.clips.last().copied();
        let dropped = span::replay_around(&mut walk.out, entry, &units, dx, dy, region);
        walk.report.items += (entry.len + 1) as u32;
        walk.report.glyphs += entry.tally.glyphs;
        walk.report.curves += entry.tally.curves;
        walk.report.culled += entry.tally.culled + dropped;
        for page in &entry.pages {
            self.residency.touch_page(*page);
        }
        self.path_keys_now.extend(entry.paths.iter().copied());
        self.images_now.extend(entry.images.iter().copied());
        if !walk.recordings.is_empty() {
            walk.laid.extend(entry.laid.iter().cloned());
        }
        if dirty.is_empty() {
            entry.revision = scene.revision();
        }
        self.span_replays += 1;
        Some(close)
    }

    fn begin_span(
        &mut self,
        position: usize,
        id: aqua_core::NodeId,
        local: Option<&Transform2D>,
        walk: &mut Walk,
    ) -> bool {
        if self
            .volatile_spans
            .get(&id)
            .is_some_and(|(seen, _)| self.span_frame - seen < VOLATILE_FRAMES)
        {
            return false;
        }
        let origin = match local {
            Some(local) => self.span_origin(walk, local),
            None => self.segment_origin(walk),
        };
        let Some(origin) = origin else {
            return false;
        };
        let unsupported = walk.report.unsupported();
        walk.recordings.push(Recording {
            id,
            segment: local.is_none(),
            open: position,
            depth: walk.transforms.len(),
            starts: Vec::new(),
            contexts: Vec::new(),
            matching: Vec::new(),
            pending_scopes: Vec::new(),
            broken: false,
            tainted: false,
            laid_start: walk.laid.len(),
            out_start: walk.out.len(),
            paths_start: self.path_keys_now.len(),
            images_start: self.images_now.len(),
            marks: Marks {
                pending: walk.report.visible_pending,
                approximated: walk.report.approximated,
                unsupported,
                glyphs: walk.report.glyphs,
                curves: walk.report.curves,
                pulsing: walk.report.animated(),
            },
            environment: Self::span_environment(walk),
            origin,
            clip: walk.clips.last().copied(),
            stamp: self.span_stamp(),
        });
        if local.is_some()
            && let Some(top) = walk.clips.last_mut()
        {
            *top = top.inflate(span::SLACK);
        }
        true
    }

    fn finish_span(&mut self, scene: &Scene, close: usize, walk: &mut Walk) {
        let Some(recording) = walk.recordings.pop() else {
            return;
        };
        if let (false, Some(top), Some(original)) =
            (recording.segment, walk.clips.last_mut(), recording.clip)
        {
            *top = original;
        }
        let laid = walk
            .laid
            .split_off(recording.laid_start.min(walk.laid.len()));
        let clean = !recording.tainted
            && walk.open.len() == recording.environment.open
            && self.text.is_balanced()
            && walk.report.visible_pending == recording.marks.pending
            && walk.report.approximated == recording.marks.approximated
            && walk.report.unsupported() == recording.marks.unsupported
            && walk.report.animated() == recording.marks.pulsing
            && self.span_stamp() == recording.stamp
            && span::cacheable(&walk.out[recording.out_start..]) == span::Taint::Clean
            && walk.out.len() - recording.out_start >= span::MIN_COMMANDS;
        if !clean && crate::profile::enabled() {
            let taint = span::cacheable(&walk.out[recording.out_start..]);
            self.span_trace.push(format!(
                "unclean@{}+{} cmds={} tainted={} open={}/{} balanced={} pend={} approx={} unsup={} pulse={} stamp={} cache={taint:?}",
                recording.open,
                close - recording.open,
                walk.out.len() - recording.out_start,
                recording.tainted,
                walk.open.len(),
                recording.environment.open,
                self.text.is_balanced(),
                walk.report.visible_pending != recording.marks.pending,
                walk.report.approximated != recording.marks.approximated,
                walk.report.unsupported() != recording.marks.unsupported,
                walk.report.animated() != recording.marks.pulsing,
                self.span_stamp() != recording.stamp,
            ));
        }
        if !walk.recordings.is_empty() {
            walk.laid.extend(laid.iter().cloned());
        }
        let region = walk.clips.last().copied();
        if !clean && region.is_none() {
            self.spans.remove(recording.id);
            return;
        }
        let full = walk.out.split_off(recording.out_start);
        let mut starts: Vec<u32> = recording
            .starts
            .iter()
            .map(|start| start - recording.out_start as u32)
            .collect();
        starts.push(full.len() as u32);
        let aligned = starts.len() == close - recording.open + 2
            && recording.contexts.len() == close - recording.open + 1;
        let aligned = aligned && !recording.broken && recording.pending_scopes.is_empty();
        let contexts = match aligned {
            true => recording.contexts,
            false => vec![None; close - recording.open + 1],
        };
        let matching = match aligned {
            true => recording.matching,
            false => vec![span::NONE; close - recording.open + 1],
        };
        if !aligned {
            starts = (0..close - recording.open + 2)
                .map(|_| full.len() as u32)
                .collect();
        }
        let culled = span::replay(&mut walk.out, &full, 0.0, 0.0, region);
        if culled > 0 {
            let after = walk.out.len() as u32;
            for outer in walk.recordings.iter_mut() {
                outer.seal_nested(
                    close + 1 - recording.open,
                    recording.out_start as u32,
                    after,
                );
            }
        }
        if !clean {
            self.spans.remove(recording.id);
            return;
        }
        let pages = span::pages_of(&full);
        let bytes = span::bytes_of(&full);
        let entry = span::Entry {
            starts,
            contexts,
            matching,
            commands: full,
            segment: recording.segment,
            len: close - recording.open,
            ids: scene
                .indices(recording.open, close + 1)
                .map(<[u32]>::to_vec)
                .unwrap_or_default(),
            revision: scene.revision(),
            origin: recording.origin,
            environment: recording.environment,
            stamp: recording.stamp,
            tally: span::Tally {
                glyphs: walk.report.glyphs - recording.marks.glyphs,
                curves: walk.report.curves - recording.marks.curves,
                culled: 0,
            },
            pages,
            laid,
            paths: self.path_keys_now[recording.paths_start..].to_vec(),
            images: self.images_now[recording.images_start..].to_vec(),
            bytes,
        };
        self.spans.insert(recording.id, entry);
    }

    pub fn lower(
        &mut self,
        scene: &Scene,
        size: Size,
        scale: f32,
        limits: PlanLimits,
    ) -> Result<Lowered, PlanError> {
        let now = self.last_now;
        let (commands, uploads, report) = self.commands(scene, size, scale, now);
        let planned = plan_repaint_parts(
            physical_extent(size, scale),
            self.clear,
            &commands,
            &self.repaints,
            limits,
        );
        self.retain_frame(commands);
        let plan = planned?;
        Ok(Lowered {
            uploads,
            plan: FramePlan {
                text_tone: self.text_tone(),
                ..plan
            },
            report,
        })
    }

    fn emit(&mut self, item: &DisplayItem, walk: &mut Walk) {
        if walk.collapsed > 0 {
            match scope_kind(item) {
                ScopeKind::Open(_) => walk.collapsed += 1,
                ScopeKind::Close(_) => walk.collapsed -= 1,
                ScopeKind::Leaf => {}
            }
            return;
        }
        let current = walk.at();
        let stays = matches!(
            item,
            DisplayItem::PushTransform(_)
                | DisplayItem::PopTransform
                | DisplayItem::PushPathClip { .. }
                | DisplayItem::VectorPath { .. }
                | DisplayItem::PushSpin(_)
                | DisplayItem::PopSpin
                | DisplayItem::Text { .. }
                | DisplayItem::PushHslTextColorMap(_)
                | DisplayItem::PushHslTextShimmer(_)
        );
        let faded = match (walk.layer.is_none(), walk.pulses.last()) {
            (true, Some(Pulsing::Breathing(factor))) if fades_with_pulse(item) => Some(*factor),
            _ => None,
        };
        let start = walk.out.len();
        self.emit_placed(item, walk, current, stays);
        if let Some(factor) = faded
            && walk.out.len() > start
        {
            let mut painted = walk.out[start..].to_vec();
            super::cull::cull(&mut painted, &[walk.seen()]);
            walk.report.pulsing |= !painted.is_empty();
            if factor < 1.0 {
                walk.out.insert(start, PaintCommand::PushOpacity(factor));
                walk.out.push(PaintCommand::PopOpacity);
            }
        }
    }

    fn emit_placed(&mut self, item: &DisplayItem, walk: &mut Walk, current: Affine, stays: bool) {
        match current.is_upright() || stays {
            true => self.emit_item(item, walk),
            false => {
                if let DisplayItem::Shader { bounds, .. } = item
                    && walk.hidden_exact(current.rect(*bounds))
                {
                    return;
                }
                let lift = Transform2D::scale(1.0 / walk.base.scale(), 1.0 / walk.base.scale())
                    .then(current.0);
                let saved = std::mem::take(&mut walk.transforms);
                let placement = walk.placement;
                walk.placement = Some(placement.map_or(lift, |outer| lift.then(outer)));
                let start = walk.out.len();
                self.emit_item(item, walk);
                walk.placement = placement;
                walk.transforms = saved;
                if scope_kind(item) == ScopeKind::Leaf && needs_layer(&walk.out[start..]) {
                    transform_layer(&mut walk.out, start, lift);
                } else {
                    walk.report.approximated += lift_commands(&mut walk.out[start..], lift);
                }
            }
        }
    }

    fn emit_item(&mut self, item: &DisplayItem, walk: &mut Walk) {
        let at = walk.at();
        let s = at.scale();
        match item {
            DisplayItem::SrgbaRect { bounds, fill } => {
                walk.emit_box(
                    at.rect(*bounds),
                    Radii::uniform(0.0),
                    Some(Paint::Solid(fill.to_oklch())),
                    None,
                );
            }
            DisplayItem::Rect {
                bounds,
                radius,
                fill,
                border_width,
                border_color,
                shadow,
            } => {
                let bounds = at.rect(*bounds);
                let radii = Radii::uniform(radius * s);
                if let Some((ox, oy, blur, color)) = shadow {
                    let spec = ShadowSpec {
                        dx: ox * s,
                        dy: oy * s,
                        sigma: blur * s * 0.5,
                        spread: 0.0,
                        color: *color,
                        inset: false,
                    };
                    let fidelity = walk.emit_shadow(bounds, radii, spec);
                    walk.note(fidelity);
                }
                let border = Border {
                    widths: Sides::uniform(border_width * s),
                    color: *border_color,
                    dashed: false,
                };
                walk.emit_box(bounds, radii, Some(Paint::Solid(*fill)), Some(border));
            }
            DisplayItem::Quad {
                bounds,
                corners,
                fill,
                border_widths,
                border_color,
                dashed,
            } => {
                let factor = walk.pulse_factor();
                let bounds = snapped(at.rect(*bounds));
                let border = Border {
                    widths: border_sides(*border_widths, s),
                    color: with_factor(*border_color, factor),
                    dashed: *dashed,
                };
                let radii = Radii::scaled(*corners, s);
                let paint = scale_paint(Paint::Solid(*fill), factor);
                walk.emit_pulsed_box(bounds, radii, Some(paint), Some(border));
            }
            DisplayItem::BackgroundPaint {
                bounds,
                corners,
                background,
            } => {
                let factor = walk.pulse_factor();
                let bounds = snapped(at.rect(*bounds));
                let paint = scale_paint(background_paint(*background, bounds), factor);
                let radii = Radii::scaled(*corners, s);
                walk.emit_pulsed_box(bounds, radii, Some(paint), None);
            }
            DisplayItem::HslaBorder {
                bounds,
                corners,
                widths,
                color,
                dashed,
            } => {
                let factor = walk.pulse_factor();
                let border = Border {
                    widths: border_sides(*widths, s),
                    color: with_factor(hsla_oklch(*color), factor),
                    dashed: *dashed,
                };
                let bounds = snapped(at.rect(*bounds));
                let radii = Radii::scaled(*corners, s);
                walk.emit_pulsed_box(bounds, radii, None, Some(border));
            }
            DisplayItem::Shadow {
                bounds,
                corners,
                layer,
            } => {
                let fidelity = walk.emit_shadow(
                    outward(at.rect(*bounds)),
                    Radii::scaled(*corners, s),
                    shadow_spec(layer, layer.color, s),
                );
                walk.note(fidelity);
            }
            DisplayItem::HslaShadow {
                bounds,
                corners,
                layer,
            } => {
                let geometry = ShadowLayer {
                    dx: layer.dx,
                    dy: layer.dy,
                    blur: layer.blur,
                    spread: layer.spread,
                    inset: layer.inset,
                    color: Oklch::TRANSPARENT,
                };
                let fidelity = walk.emit_shadow(
                    outward(at.rect(*bounds)),
                    Radii::scaled(*corners, s),
                    shadow_spec(&geometry, hsla_oklch(layer.color), s),
                );
                walk.note(fidelity);
            }
            DisplayItem::PushClip { bounds, radius } => {
                let rect = at.rect(*bounds);
                self.push_clip(walk, rect, Radii::uniform(radius * s));
            }
            DisplayItem::PushRoundedClip { bounds, corners } => {
                let rect = at.rect(*bounds);
                self.push_clip(walk, rect, Radii::scaled(*corners, s));
            }
            DisplayItem::PushPathClip { bounds, path } => {
                let rect = outward(at.rect(*bounds));
                walk.open_clip(rect);
                let tiles = self.path_mask(path, at, walk);
                walk.out.push(PaintCommand::PushMask {
                    bounds: rect,
                    tiles,
                });
            }
            DisplayItem::PushContentMask { bounds } => {
                let rect = outward(at.rect(*bounds));
                walk.open_clip(rect);
                walk.out.push(PaintCommand::PushClip(rect));
            }
            DisplayItem::PopClip => match walk.close(Scope::Clip) {
                true => walk.out.push(PaintCommand::PopClip),
                false => walk.skip(Unsupported::UnbalancedScope),
            },
            DisplayItem::PushOpacity(opacity) if *opacity <= 0.0 => walk.collapsed = 1,
            DisplayItem::PushOpacity(opacity) => {
                walk.open.push(Scope::Opacity);
                walk.out
                    .push(PaintCommand::PushOpacity(opacity.clamp(0.0, 1.0)));
            }
            DisplayItem::PopOpacity => match walk.close(Scope::Opacity) {
                true => walk.out.push(PaintCommand::PopOpacity),
                false => walk.skip(Unsupported::UnbalancedScope),
            },
            DisplayItem::PushContentBlur { bounds, radius } => {
                walk.open.push(Scope::Blur);
                walk.out.push(PaintCommand::PushContentBlur {
                    bounds: at.rect(*bounds),
                    radius: radius * s,
                });
            }
            DisplayItem::PopContentBlur => match walk.close(Scope::Blur) {
                true => walk.out.push(PaintCommand::PopContentBlur),
                false => walk.skip(Unsupported::UnbalancedScope),
            },
            DisplayItem::BackdropBlur { bounds, radius } => {
                walk.out.push(PaintCommand::BackdropBlur(BackdropBlur {
                    bounds: at.rect(*bounds),
                    radius: radius * s,
                    corner_radius: 0.0,
                    mask: None,
                }));
            }
            DisplayItem::BackdropBlurRounded {
                bounds,
                radius,
                corners,
            } => {
                let bounds = at.rect(*bounds);
                let radii = Radii::scaled(*corners, s).fitted(bounds);
                let blur = |corner_radius: f32| {
                    PaintCommand::BackdropBlur(BackdropBlur {
                        bounds,
                        radius: radius * s,
                        corner_radius,
                        mask: None,
                    })
                };
                match radii.is_uniform() {
                    true => walk.out.push(blur(radii.max())),
                    false => walk.out.extend([radii.clip(bounds), blur(0.0), PaintCommand::PopClip]),
                }
            }
            DisplayItem::BackdropBlurPath {
                transformed_window_logical_bounds,
                path,
                radius,
            } => {
                if !walk.hidden(at.rect(*transformed_window_logical_bounds), 1.0) {
                    self.emit_blur_path(path, radius * s, at, walk);
                }
            }
            DisplayItem::PushTransform(local) => {
                let next = snapped_nest(walk, at, local);
                match next.finite() && next.scale() > f32::EPSILON {
                    true => walk.transforms.push(next),
                    false => walk.collapsed = 1,
                }
            }
            DisplayItem::PopTransform => match walk.transforms.pop() {
                None => walk.skip(Unsupported::UnbalancedScope),
                Some(_) => {
                    walk.closed = walk.recordings.last().is_some_and(|recording| {
                        !recording.segment && recording.depth == walk.transforms.len()
                    });
                }
            },
            DisplayItem::Text {
                at: origin,
                run,
                color,
                opacity,
                gradient,
            } => {
                let first = walk.out.len();
                self.emit_text(*origin, run.id, *color, *opacity, walk);
                if let Some((fill, bounds)) = gradient
                    && let Some(ink) = aqua_graph::TextInk::new(*fill, *bounds, at.0)
                {
                    for command in &mut walk.out[first..] {
                        match command {
                            PaintCommand::Glyphs(run) => run.ink = Some(ink),
                            PaintCommand::Slug(run) => run.ink = Some(ink),
                            _ => {}
                        }
                    }
                }
            }
            DisplayItem::Image {
                bounds,
                layer,
                fit,
                position,
                source,
                opacity,
                rounded_clip,
            } => self.emit_image(
                *layer,
                at.rect(*bounds),
                Some((*fit, *position, *source)),
                *opacity,
                *rounded_clip * s,
                walk,
            ),
            DisplayItem::External {
                bounds,
                layer,
                opacity,
                rounded_clip,
            } => self.emit_image(
                *layer,
                at.rect(*bounds),
                None,
                *opacity,
                *rounded_clip * s,
                walk,
            ),
            DisplayItem::Vector {
                bounds,
                source,
                opacity,
            } => self.emit_vector(source.clone(), at.rect(*bounds), *opacity, walk),
            DisplayItem::SvgMask {
                bounds,
                source,
                tint,
                opacity,
            } => {
                let destination = at.rect(*bounds);
                if walk.hidden(destination, 0.0) {
                    return;
                }
                let vector = self.vectors.svg(source, tint.map(hsla_oklch));
                self.emit_vector(vector, destination, *opacity, walk);
            }
            DisplayItem::TransformedSvg {
                bounds,
                source,
                tint,
                opacity,
                transform,
            } => {
                let placing = transform.placing(*bounds);
                let placed = at.nested(placing);
                if !(placed.finite() && placed.scale() > f32::EPSILON)
                    || walk.hidden(placed.rect(*bounds), 0.0)
                {
                    return;
                }
                walk.transforms.push(placed);
                self.emit(
                    &DisplayItem::SvgMask {
                        bounds: *bounds,
                        source: source.clone(),
                        tint: Some(*tint),
                        opacity: *opacity,
                    },
                    walk,
                );
                walk.transforms.pop();
            }
            DisplayItem::VectorPath {
                path,
                transformed_window_logical_bounds,
            } => {
                if !walk.hidden(at.rect(*transformed_window_logical_bounds), 1.0) {
                    self.emit_path(path, at, walk)
                }
            }
            DisplayItem::TriangleMesh {
                bounds,
                corners,
                mesh,
                style,
            } => self.emit_mesh(snapped(at.rect(*bounds)), *corners, mesh, style, s, walk),
            DisplayItem::Shape {
                bounds,
                program,
                target,
                transition,
                ..
            } => {
                let canvas = at.rect(*bounds);
                match (walk.off_surface(canvas), walk.visibility(canvas, 0.0)) {
                    (false, Visibility::Shown) => {}
                    (false, Visibility::Culled) => {
                        self.shapes.keep(walk.item);
                        return;
                    }
                    (true, _) | (_, Visibility::Clipped) => return,
                }
                let pending = walk.report.visible_pending;
                let transition = match walk.reduced_motion {
                    true => aqua_core::shape::ShapeTransition {
                        duration: std::time::Duration::ZERO,
                        ..*transition
                    },
                    false => *transition,
                };
                let (commands, morphing) = self.shapes.paint(
                    walk.item,
                    *bounds,
                    program,
                    *target,
                    transition,
                    walk.now_secs,
                );
                let animating = !walk.reduced_motion
                    && paints_motion(&commands, self.shader_clock(walk.now_secs).runs());
                walk.report.shape_animation |= morphing;
                for command in commands {
                    if !matches!(command, DisplayItem::Shape { .. }) {
                        self.emit(&command, walk);
                    }
                }
                if morphing || animating || walk.report.visible_pending > pending {
                    walk.report.moving_shapes.push(walk.node());
                }
            }
            DisplayItem::Shader {
                bounds,
                program,
                parameters,
                animated,
            } => {
                let destination = snapped(at.rect(*bounds));
                if destination.w <= 0.0 || destination.h <= 0.0 || walk.hidden_exact(destination) {
                    return;
                }
                let clock = self.shader_clock(walk.now_secs);
                let time = match animated {
                    true => clock.seconds() as f32,
                    false => 0.0,
                };
                let mut params = vec![destination.w, destination.h, time, s];
                params.extend_from_slice(parameters);
                let spec = aqua_graph::CustomPassSpec {
                    isolate_backdrop: false,
                    name: program.name.to_string(),
                    hlsl: program.hlsl.to_string(),
                    entry: program.entry.to_string(),
                    compiled: program.compiled.clone(),
                    bounds: destination,
                    params,
                    reference: program.reference,
                };
                walk.out.push(PaintCommand::PushCustomEffect {
                    bounds: destination,
                    spec,
                });
                walk.out.push(PaintCommand::PopCustomEffect);
                walk.report.shader_animation |= *animated && clock.runs();
            }
            DisplayItem::PushQuadPulse(pulse) if self.liftable.contains_key(&walk.layer_key()) => {
                let key = walk.layer_key();
                let lifted = &self.liftable[&key];
                walk.layer = Some(LayerBuild {
                    key,
                    clip: walk.clips.last().copied(),
                    corners: lifted
                        .corners
                        .iter()
                        .map(|(rect, corners)| {
                            Radii::scaled(*corners, walk.base.scale())
                                .clip(walk.base.rect(*rect))
                        })
                        .collect(),
                    opacity: lifted.opacity,
                    reach: walk.base.rect(lifted.reach),
                    start: walk.out.len(),
                    motion: LayerMotion::Breathing(Breathing {
                        period_ms: pulse.period_ms,
                        floor: pulse.min_opacity,
                    }),
                });
            }
            DisplayItem::PopQuadPulse | DisplayItem::PopSpin if walk.layer.is_some() => {
                if let Some(layer) = walk
                    .layer
                    .take()
                    .and_then(|layer| layer.finish(&mut walk.out, walk.surface))
                {
                    walk.layers.push(layer);
                }
            }
            DisplayItem::PushSpin(spin) if self.liftable.contains_key(&walk.layer_key()) => {
                let key = walk.layer_key();
                let lifted = &self.liftable[&key];
                let center = at.0.apply(spin.center);
                walk.layer = Some(LayerBuild {
                    key,
                    clip: walk.clips.last().copied(),
                    corners: Vec::new(),
                    opacity: lifted.opacity,
                    reach: walk.base.rect(lifted.reach),
                    start: walk.out.len(),
                    motion: LayerMotion::Turning {
                        period_ms: spin.period_ms,
                        center: [center.x, center.y],
                    },
                });
            }
            DisplayItem::PushSpin(spin) => {
                let cycle = super::lift::spin_cycle(spin);
                match !walk.reduced_motion && cycle.moves() {
                    true => {
                        let turn = self.pulse_cycles.sample(walk.item, cycle, walk.now_secs);
                        let local =
                            Transform2D::rotate_about(spin.center, turn * std::f32::consts::TAU);
                        walk.transforms.push(at.nested(local));
                        walk.spins.push(Spinning::Turning {
                            start: walk.out.len(),
                        });
                    }
                    false => {
                        walk.transforms.push(at.nested(Transform2D::IDENTITY));
                        walk.spins.push(Spinning::Still);
                    }
                }
            }
            DisplayItem::PopSpin => match (walk.transforms.pop(), walk.spins.pop()) {
                (Some(_), Some(Spinning::Turning { start })) => {
                    let mut painted = walk.out[start..].to_vec();
                    super::cull::cull(&mut painted, &[walk.seen()]);
                    walk.report.spinning |= !painted.is_empty();
                }
                (Some(_), Some(_)) => {}
                _ => walk.skip(Unsupported::UnbalancedScope),
            },
            DisplayItem::PushQuadPulse(pulse) => {
                let cycle = super::lift::pulse_cycle(pulse);
                walk.pulses.push(match !walk.reduced_motion && cycle.moves() {
                    true => Pulsing::Breathing(self.pulse_cycles.sample(
                        walk.item,
                        cycle,
                        walk.now_secs,
                    )),
                    false => Pulsing::Still,
                });
            }
            DisplayItem::PopQuadPulse => {
                if walk.pulses.pop().is_none() {
                    walk.skip(Unsupported::UnbalancedScope);
                }
            }
            DisplayItem::PushTextColorMap(map) => self.text.push_legacy(*map),
            DisplayItem::PopTextColorMap => self.pop_text(TextScope::LegacyMap, walk),
            DisplayItem::PushHslTextColorMap(map) => {
                self.text.push_map(placed_map(*map, walk.at()), None)
            }
            DisplayItem::PushHslTextShimmer(shimmer) => {
                let swept = at.rect(shimmer.map.bounds);
                let still = walk.reduced_motion
                    || walk.off_surface(swept)
                    || walk.visibility(swept, 0.0) == Visibility::Clipped;
                if still {
                    self.text.push_map(placed_map(shimmer.map, walk.at()), None);
                } else {
                    self.shimmer.phase(shimmer, walk.now_secs);
                    let placed = HslTextShimmer {
                        map: placed_map(shimmer.map, walk.at()),
                        ..*shimmer
                    };
                    self.text.push_map(placed.map, Some(placed));
                }
            }
            DisplayItem::PopHslTextColorMap => self.pop_text(TextScope::Map, walk),
            DisplayItem::PushHslTextColor(color) => self.text.push_color(*color),
            DisplayItem::PopHslTextColor => self.pop_text(TextScope::Color, walk),
            DisplayItem::PushTextOpacity(ranges) => self.text.push_opacity(ranges.clone()),
            DisplayItem::PopTextOpacity => self.pop_text(TextScope::Opacity, walk),
            DisplayItem::PushHslaTextSelection(selection) => {
                self.text.push_selection(selection.clone())
            }
            DisplayItem::PopHslaTextSelection => self.pop_text(TextScope::Selection, walk),
            DisplayItem::PushSourceHslTextColor(color) => self.text.push_source(*color),
            DisplayItem::PopSourceHslTextColor => self.pop_text(TextScope::SourceColor, walk),
        }
    }

    fn pop_text(&mut self, scope: TextScope, walk: &mut Walk) {
        if !self.text.pop(scope) {
            walk.skip(Unsupported::UnbalancedScope);
        }
    }

    fn push_clip(&mut self, walk: &mut Walk, rect: Rect, radii: Radii) {
        let rect = if radii.max() > 0.0 {
            snapped(rect)
        } else {
            rect
        };
        walk.open_clip(rect);
        walk.out.push(radii.clip(rect));
    }

    fn emit_text(
        &mut self,
        origin: [f32; 2],
        run_id: u64,
        scene_color: Oklch,
        opacity: f32,
        walk: &mut Walk,
    ) {
        let shared = {
            let guard = self.runs.lock();
            guard.resolve(RunId(run_id)).and_then(|handle| {
                handle.layout.laid_out_shared().map(|laid| {
                    (
                        laid,
                        handle.layout.scale(),
                        handle.layout.vertical_overhang(),
                    )
                })
            })
        };
        let Some((laid, run_scale, overhang)) = shared else {
            walk.report.visible_pending += 1;
            return;
        };
        if !walk.recordings.is_empty() {
            walk.laid.push((run_id, laid.clone()));
        }
        let at = walk.at();
        let scene_scale = at.scale();
        let s = scene_scale / run_scale;
        let (base_x, base_y) = at.point(origin[0], origin[1]);
        let raster_transform = (!at.is_upright() || !at.is_uniform()).then(|| {
            let scale = scene_scale.recip();
            let linear = Linear2::scale(scale, scale).then(Linear2::of(at.0));
            let about_pen = |matrix: Linear2| {
                let [x, y] = matrix.apply([base_x, base_y]);
                Transform2D {
                    a: matrix.a,
                    b: matrix.b,
                    c: matrix.c,
                    d: matrix.d,
                    tx: base_x - x,
                    ty: base_y - y,
                }
            };
            let inverse = linear.inverse().expect("invariant: collapsed text transforms have been removed");
            (about_pen(linear), about_pen(inverse))
        });
        if walk.cull.is_some() && raster_transform.is_none() {
            let pad = TEXT_OVERHANG_PAD * scene_scale
                + (TEXT_OVERHANG_RATIO * laid.size.1).max(overhang) * s;
            let ink = Rect {
                x: base_x,
                y: base_y,
                w: laid.size.0 * s,
                h: laid.size.1 * s,
            };
            if walk.hidden(ink, pad) {
                if let Some(entry) = self.run_cache.entries.get(&run_id) {
                    for page in &entry.pages {
                        self.residency.touch_page(*page);
                    }
                }
                return;
            }
        }
        let lines = if laid.lines.len() > 1
            && raster_transform.is_none()
            && self.begun.is_none()
            && self.transition.is_none()
            && walk.placement.is_none()
            && walk.layer.is_none()
            && !walk.open.contains(&Scope::Blur)
        {
            let mut region = walk.seen();
            if let Some(cull) = walk.cull {
                region = region.intersect(cull);
            }
            let pad = CULL_EDGE_PAD + TEXT_OVERHANG_PAD * scene_scale + overhang * s;
            let first = laid
                .lines
                .partition_point(|line| base_y + (line.y_top + line.height) * s + pad <= region.y);
            let count = laid.lines[first..]
                .partition_point(|line| base_y + line.y_top * s - pad < region.bottom());
            &laid.lines[first..first + count]
        } else {
            &laid.lines[..]
        };
        let complete = lines.len() == laid.lines.len();
        if !complete {
            for recording in &mut walk.recordings {
                recording.tainted = true;
            }
        }
        let mapped = self.text.has_map();
        let plain = !mapped && !self.text.has_base();
        let phase = match self.text.shimmer() {
            Some(shimmer) if !walk.reduced_motion => self.shimmer.phase(&shimmer, walk.now_secs),
            _ => 0.0,
        };
        let map_bounds = self.text.top_map().map_or(walk.surface, |map| map.bounds);
        let gpu_shimmer = self
            .text
            .shimmer()
            .filter(|shimmer| {
                !self.text.has_legacy_map() && map_bounds.w > 0.0 && shimmer.map.spread > 0.0
            })
            .map(|shimmer| {
                let target = color::text_color(shimmer.map.target);
                SlugShimmer {
                    key: shimmer.key,
                    target: [target[0], target[1], target[2]],
                    origin_x: map_bounds.x,
                    inv_width: 1.0 / map_bounds.w,
                    width: shimmer.map.spread.clamp(0.0, 100.0) / 100.0,
                    phase,
                    delay_secs: shimmer.delay.as_secs_f64(),
                    duration_secs: shimmer.duration.as_secs_f64(),
                }
            });
        let slug_plain = plain || (gpu_shimmer.is_some() && !self.text.has_base());
        let mut batches: Vec<GlyphBatch> = Vec::new();
        let mut color_images: Vec<PaintCommand> = Vec::new();
        let mut color_pens: Vec<PenY> = Vec::new();
        let mut last_color: Option<([f32; 4], Oklch)> = None;
        let moving = !walk.transforms.is_empty()
            && (raster_transform.is_some() || (scene_scale / walk.base.scale() - 1.0).abs() > 1.0e-3);
        let mut curves: Vec<(Option<TextInk>, Vec<SlugInstance>)> = Vec::new();
        let signature = self
            .text
            .cache_signature()
            .filter(|_| complete && !moving && phase == 0.0)
            .map(|text| {
                [
                    (base_x - base_x.floor()).to_bits(),
                    s.to_bits(),
                    scene_color.l.to_bits(),
                    scene_color.c.to_bits(),
                    scene_color.h.to_bits(),
                    scene_color.alpha.to_bits(),
                    opacity.to_bits(),
                    text[0] ^ (text[1] << 1),
                    text[2],
                    text[3],
                    text[4],
                ]
            });
        let stamp = self.span_stamp();
        if let Some(signature) = signature
            && let Some(entry) = self.run_cache.entries.get(&run_id).filter(|entry| {
                entry.signature == signature
                    && entry.stamp == stamp
                    && ((entry.curves == 0 && laid.gradients.is_empty())
                        || entry.base == (base_x, base_y))
                    && Arc::ptr_eq(&entry.laid, &laid)
                    && touch_curves(&entry.commands, &mut self.slug_store, &mut self.path_store)
            })
        {
            match entry.base == (base_x, base_y) {
                true => walk.out.extend(entry.commands.iter().cloned()),
                false => {
                    let dx = base_x.floor() - entry.base.0.floor();
                    walk.out.extend(
                        entry
                            .commands
                            .iter()
                            .zip(&entry.pens)
                            .map(|(command, pens)| replaced(command, pens, dx, base_y)),
                    );
                }
            }
            walk.report.glyphs += entry.glyphs;
            walk.report.curves += entry.curves;
            walk.report.cached_text_runs += 1;
            for page in &entry.pages {
                self.residency.touch_page(*page);
            }
            return;
        }
        let started = walk.out.len();
        let glyphs_before = walk.report.glyphs;
        let curves_before = walk.report.curves;
        let skipped_before = walk.report.unsupported();
        let mut pages: Vec<PageId> = Vec::new();
        let fonts_revision = self.fonts.revision();
        for line in lines {
            let mut active = None;
            let mut line_ink = None;
            for glyph in &line.glyphs {
                let ink = if laid.gradients.is_empty() || self.text.selection_ink(glyph).is_some() {
                    None
                } else {
                    let byte = glyph.src_byte_start;
                    let index = laid
                        .gradients
                        .partition_point(|(range, _)| range.end <= byte);
                    let gradient = laid
                        .gradients
                        .get(index)
                        .filter(|(range, _)| range.contains(&byte))
                        .map(|(_, gradient)| *gradient);
                    if gradient != active {
                        active = gradient;
                        line_ink = gradient.and_then(|fill| {
                            TextInk::new(
                                fill,
                                Rect {
                                    x: origin[0],
                                    y: origin[1] + line.y_top / run_scale,
                                    w: line.width / run_scale,
                                    h: line.height / run_scale,
                                },
                                at.0,
                            )
                        });
                    }
                    line_ink
                };
                if moving || glyph.font_size_px * s >= SLUG_TEXT_PX {
                    let key = raster_key(glyph, 0);
                    let looked = match self.slug_store.resident(&key, fonts_revision) {
                        Some(found) => found,
                        None => {
                            let mut fonts = self.fonts.lock();
                            self.slug_store
                                .lookup(&mut self.slug_cache, &mut fonts, &key)
                        }
                    };
                    match looked {
                        StoreLookup::Stored(stored) => {
                            let factor = opacity * self.text.range_opacity(glyph);
                            let tinted = match gpu_shimmer.is_some() {
                                true => self.tint_unmapped(
                                    glyph,
                                    scene_color,
                                    factor,
                                    slug_plain,
                                    &mut last_color,
                                ),
                                false => {
                                    let center =
                                        base_x + (glyph.x + glyph.x_offset + glyph.w * 0.5) * s;
                                    self.tint(
                                        glyph,
                                        scene_color,
                                        factor,
                                        (plain, phase, map_bounds, scene_scale, center),
                                        &mut last_color,
                                    )
                                }
                            };
                            let pen = at.point(
                                origin[0] + (glyph.x + glyph.x_offset) / run_scale,
                                origin[1]
                                    + (line.baseline_y + glyph.y - glyph.y_offset) / run_scale,
                            );
                            let size = glyph.font_size_px / run_scale;
                            let instance = SlugInstance {
                                origin: [pen.0, pen.1],
                                linear: Linear2::scale(size, -size).then(Linear2::of(at.0)),
                                glyph: stored.index,
                                em_bounds: stored.em_bounds,
                                color: tinted,
                                clip: None,
                                opacity: 1.0,
                            };
                            match curves.last_mut() {
                                Some((prior, glyphs)) if *prior == ink => glyphs.push(instance),
                                _ => curves.push((ink, vec![instance])),
                            }
                            walk.report.glyphs += 1;
                            walk.report.curves += 1;
                            continue;
                        }
                        StoreLookup::Blank => continue,
                        StoreLookup::Unsupported => {}
                    }
                }
                let x = base_x + (glyph.x + glyph.x_offset) * s;
                let (pixel_x, subpixel) = quantize_x(x);
                let relative_y = (line.baseline_y + glyph.y - glyph.y_offset) * s;
                let pen_y = (base_y + relative_y).round() as i32;
                let factor = opacity * self.text.range_opacity(glyph);
                let center = x + glyph.w * s * 0.5;
                let foreground = self.tint(
                    glyph,
                    scene_color,
                    1.0,
                    (plain, phase, map_bounds, scene_scale, center),
                    &mut last_color,
                );
                let tinted = with_factor(foreground, factor);
                let mut key = raster_key(glyph, subpixel);
                key.size_bits = quantize_size(glyph.font_size_px * s).to_bits();
                key.ink = self.ink(tinted);
                let resolved = self.resolver.resolve_shared_with(
                    &mut self.residency,
                    &self.fonts,
                    &key,
                    || aqua_core::Srgba8(foreground.to_srgb8()),
                );
                let slot = match resolved {
                    Ok(slot) => slot,
                    Err(_) => {
                        walk.skip(Unsupported::GlyphBudget);
                        continue;
                    }
                };
                let (GlyphSlot::Mask(Slot::Resident(placement))
                | GlyphSlot::Subpixel(Slot::Resident(placement))
                | GlyphSlot::Color(Slot::Resident(placement))) = slot
                else {
                    continue;
                };
                walk.report.glyphs += 1;
                if !pages.contains(&placement.page) {
                    pages.push(placement.page);
                }
                let glyph_x = match slot {
                    GlyphSlot::Color(_) => pixel_x + i32::from(subpixel >= SUBPIXEL_STEPS / 2),
                    GlyphSlot::Mask(_) | GlyphSlot::Subpixel(_) => pixel_x,
                };
                let bounds = Rect {
                    x: (glyph_x + placement.bearing[0]) as f32,
                    y: (pen_y - placement.bearing[1]) as f32,
                    w: placement.width as f32,
                    h: placement.height as f32,
                };
                match slot {
                    GlyphSlot::Mask(_) | GlyphSlot::Subpixel(_) => {
                        if self.text.shimmer().is_some() {
                            walk.report.cpu_shimmer = true;
                        }
                        let entry = Glyph {
                            bounds,
                            texels: texel_rect(&placement, full_source()),
                            color: tinted,
                        };
                        let pen = PenY {
                            relative: relative_y,
                            bearing: placement.bearing[1],
                        };
                        match batches.last_mut() {
                            Some(batch) if batch.page == placement.page && batch.ink == ink => {
                                batch.glyphs.push(entry);
                                batch.pens.push(pen);
                            }
                            _ => batches.push(GlyphBatch {
                                page: placement.page,
                                ink,
                                glyphs: vec![entry],
                                pens: vec![pen],
                            }),
                        }
                    }
                    GlyphSlot::Color(_) => {
                        color_pens.push(PenY {
                            relative: relative_y,
                            bearing: placement.bearing[1],
                        });
                        push_image(
                            &mut color_images,
                            &placement,
                            bounds,
                            full_source(),
                            factor,
                            0.0,
                        );
                    }
                }
            }
        }
        let mut run_pens: Vec<Vec<PenY>> = Vec::new();
        for GlyphBatch {
            page,
            ink,
            glyphs,
            pens,
        } in batches
        {
            let ink = match raster_transform {
                Some((_, inverse)) => ink.and_then(|ink| ink.transformed(inverse)),
                None => ink,
            };
            walk.out.push(PaintCommand::Glyphs(GlyphRun {
                ink,
                atlas: texture_handle(page),
                coverage: match page.format {
                    aqua_media::atlas::PageFormat::Color8 => Coverage::Subpixel,
                    aqua_media::atlas::PageFormat::Mask8 => Coverage::Text,
                },
                glyphs: glyphs.into(),
            }));
            run_pens.push(pens);
        }
        if let Some((transform, _)) = raster_transform {
            transform_layer(&mut walk.out, started, transform);
            walk.report.approximated += lift_commands(&mut color_images, transform);
        }
        for (ink, curves) in curves {
            walk.out.push(PaintCommand::Slug(SlugRun {
                ink,
                store: STORE_HANDLE,
                glyphs: curves.into(),
                shimmer: gpu_shimmer,
            }));
        }
        walk.out.extend(color_images);
        if let Some(signature) = signature
            .filter(|_| walk.report.unsupported() == skipped_before && self.span_stamp() == stamp)
        {
            let commands = walk.out[started..].to_vec();
            let mut color_pens = color_pens.into_iter();
            let mut run_pens = run_pens.into_iter();
            let pens: Vec<Vec<PenY>> = commands
                .iter()
                .map(|command| match command {
                    PaintCommand::Glyphs(_) => run_pens.next().unwrap_or_default(),
                    PaintCommand::Image(_) => color_pens.next().into_iter().collect(),
                    _ => Vec::new(),
                })
                .collect();
            self.run_cache.insert(
                run_id,
                RunEntry {
                    signature,
                    laid: laid.clone(),
                    stamp,
                    base: (base_x, base_y),
                    bytes: run_bytes(&commands),
                    commands,
                    pens,
                    pages,
                    glyphs: walk.report.glyphs - glyphs_before,
                    curves: walk.report.curves - curves_before,
                },
            );
        }
    }

    fn tint_unmapped(
        &self,
        glyph: &aqua_text::layout::LaidGlyph,
        scene_color: Oklch,
        factor: f32,
        plain: bool,
        last_color: &mut Option<([f32; 4], Oklch)>,
    ) -> Oklch {
        if let Some(ink) = self.text.selection_ink(glyph) {
            return color::oklch(color::with_alpha(ink, factor));
        }
        match plain && glyph_is_plain(glyph) {
            true => with_factor(scene_color, factor),
            false => {
                let base = self.text.base(glyph, scene_color);
                let finished = color::with_alpha(base, factor);
                match *last_color {
                    Some((previous, converted)) if previous == finished => converted,
                    _ => {
                        let converted = color::oklch(finished);
                        *last_color = Some((finished, converted));
                        converted
                    }
                }
            }
        }
    }

    fn tint(
        &self,
        glyph: &aqua_text::layout::LaidGlyph,
        scene_color: Oklch,
        factor: f32,
        (plain, phase, map_bounds, scale, center): (bool, f32, Rect, f32, f32),
        last_color: &mut Option<([f32; 4], Oklch)>,
    ) -> Oklch {
        if let Some(ink) = self.text.selection_ink(glyph) {
            return color::oklch(color::with_alpha(ink, factor));
        }
        match plain && glyph_is_plain(glyph) {
            true => with_factor(scene_color, factor),
            false => {
                let base = self.text.base(glyph, scene_color);
                let shaded = self.text.mapped(base, center, phase, map_bounds, scale);
                let finished = color::with_alpha(shaded, factor);
                match *last_color {
                    Some((previous, converted)) if previous == finished => converted,
                    _ => {
                        let converted = color::oklch(finished);
                        *last_color = Some((finished, converted));
                        converted
                    }
                }
            }
        }
    }

    fn emit_image(
        &mut self,
        layer: u64,
        bounds: Rect,
        fit: Option<(aqua_core::image::ImageFit, Point, Rect)>,
        opacity: f32,
        radius: f32,
        walk: &mut Walk,
    ) {
        let Some(image) = self.retained.get(&layer).cloned() else {
            walk.report.visible_pending += 1;
            return;
        };
        if walk.hidden(bounds, 0.0) {
            return;
        }
        let (destination, source, clipped) = match fit {
            None => (bounds, full_source(), false),
            Some((fit, position, source)) => {
                let natural = Size {
                    w: image.width as f32,
                    h: image.height as f32,
                };
                match ImagePlacement::resolve(bounds, natural, fit, position, source) {
                    Ok(placed) => (placed.destination, placed.source, true),
                    Err(_) => (bounds, source, false),
                }
            }
        };
        let level = reduction_level(
            image.width,
            image.height,
            destination.w / source.w.max(1e-3),
            destination.h / source.h.max(1e-3),
        );
        let key = match level {
            0 => image_key(layer, &image),
            level => ImageKey {
                asset: layer,
                frame: level,
                width: image.width >> level,
                height: image.height >> level,
            },
        };
        let slot = self.residency.image_with(key, || {
            let pixels = image.pixels.premultiplied();
            if level == 0 {
                return pixels.into_owned();
            }
            let levels = self.reduced.entry(layer).or_default();
            if !levels.contains(&key) {
                levels.push(key);
            }
            reduce(&pixels, image.width, image.height, level).pixels
        });
        let Ok(Slot::Resident(placement)) = slot else {
            walk.report.visible_pending += 1;
            return;
        };
        let overflow = clipped
            && (destination.x < bounds.x
                || destination.y < bounds.y
                || destination.right() > bounds.right()
                || destination.bottom() > bounds.bottom());
        self.images_now.push(layer);
        if overflow {
            walk.out.push(PaintCommand::PushClip(bounds));
        }
        push_image(
            &mut walk.out,
            &placement,
            destination,
            source,
            opacity,
            radius,
        );
        if overflow {
            walk.out.push(PaintCommand::PopClip);
        }
    }

    fn emit_vector(
        &mut self,
        source: aqua_core::vector::VectorSource,
        physical: Rect,
        opacity: f32,
        walk: &mut Walk,
    ) {
        if let Some((key, scene)) = self.vectors.curves(&source)
            && self.emit_curve_scene(key, &scene, physical, opacity, walk)
        {
            return;
        }
        let width = physical.w.round().max(1.0) as u32;
        let height = physical.h.round().max(1.0) as u32;
        match self
            .residency
            .vector(&source, width, height, VectorMode::Color)
        {
            Ok(Slot::Resident(placement)) => push_image(
                &mut walk.out,
                &placement,
                physical,
                full_source(),
                opacity,
                0.0,
            ),
            Ok(Slot::Blank { .. }) => {}
            Err(_) => walk.skip(Unsupported::VectorFailed),
        }
    }

    fn path_mask(
        &mut self,
        path: &aqua_core::vector::VectorPath,
        at: Affine,
        walk: &mut Walk,
    ) -> Vec<aqua_graph::BlurMask> {
        let Some(raster) = self.vectors.path(path, at.0) else {
            walk.skip(Unsupported::PathFailed);
            return Vec::new();
        };
        let mut tiles = Vec::new();
        for raster in self.vectors.tiles(raster) {
            match self.residency.vector(
                &raster.source,
                raster.width,
                raster.height,
                VectorMode::Mask,
            ) {
                Ok(Slot::Resident(placement)) => {
                    self.path_keys_now.push(Residency::vector_key(
                        &raster.source,
                        raster.width,
                        raster.height,
                    ));
                    tiles.push(aqua_graph::BlurMask {
                        source: texture_handle(placement.page),
                        bounds: raster.placement,
                        texels: texel_rect(&placement, full_source()),
                    });
                }
                Ok(Slot::Blank { .. }) => {}
                Err(_) => {
                    walk.skip(Unsupported::PathFailed);
                    return Vec::new();
                }
            }
        }
        tiles
    }

    fn emit_blur_path(
        &mut self,
        path: &aqua_core::vector::VectorPath,
        radius: f32,
        at: Affine,
        walk: &mut Walk,
    ) {
        let Some(raster) = self.vectors.path(path, at.0) else {
            walk.skip(Unsupported::PathFailed);
            return;
        };
        for raster in self.vectors.tiles(raster) {
            match self.residency.vector(
                &raster.source,
                raster.width,
                raster.height,
                VectorMode::Mask,
            ) {
                Ok(Slot::Resident(placement)) => {
                    self.path_keys_now.push(Residency::vector_key(
                        &raster.source,
                        raster.width,
                        raster.height,
                    ));
                    walk.out.push(PaintCommand::BackdropBlur(BackdropBlur {
                        bounds: raster.placement,
                        radius,
                        corner_radius: 0.0,
                        mask: Some(aqua_graph::BlurMask {
                            source: texture_handle(placement.page),
                            bounds: raster.placement,
                            texels: texel_rect(&placement, full_source()),
                        }),
                    }));
                }
                Ok(Slot::Blank { .. }) => {}
                Err(_) => walk.skip(Unsupported::PathFailed),
            }
        }
    }

    fn emit_path(&mut self, path: &aqua_core::vector::VectorPath, at: Affine, walk: &mut Walk) {
        let described = web_time::Instant::now();
        let Some(raster) = self.vectors.path(path, at.0) else {
            walk.skip(Unsupported::PathFailed);
            return;
        };
        let described = described.elapsed();
        if self.emit_curve_path(&raster, walk) {
            return;
        }
        let tint = match path.background {
            BackgroundPaint::Solid(value) => Some(color::oklch(color::hsla(value)).with_alpha(1.0)),
            BackgroundPaint::LinearGradient { stops, .. } => {
                let first = color::hsla(stops[0].color);
                let second = color::hsla(stops[1].color);
                (first[..3] == second[..3]).then(|| color::oklch(first).with_alpha(1.0))
            }
        };
        let mode = match tint {
            Some(_) => VectorMode::Mask,
            None => VectorMode::Color,
        };
        for raster in self.vectors.tiles(raster) {
            let resident = web_time::Instant::now();
            let slot = self
                .residency
                .vector(&raster.source, raster.width, raster.height, mode);
            crate::profile::note(|| {
                format!(
                    "path_raster={}x{} describe_us={} resident_us={} style={}",
                    raster.width,
                    raster.height,
                    described.as_micros(),
                    resident.elapsed().as_micros(),
                    path_style_label(path)
                )
            });
            match slot {
                Ok(Slot::Resident(placement)) => {
                    self.path_keys_now.push(Residency::vector_key(
                        &raster.source,
                        raster.width,
                        raster.height,
                    ));
                    match tint {
                        Some(color) => walk.out.push(PaintCommand::Glyphs(GlyphRun {
                            ink: None,
                            atlas: texture_handle(placement.page),
                            coverage: Coverage::Exact,
                            glyphs: vec![Glyph {
                                bounds: raster.placement,
                                texels: texel_rect(&placement, full_source()),
                                color,
                            }]
                            .into(),
                        })),
                        None => push_image(
                            &mut walk.out,
                            &placement,
                            raster.placement,
                            full_source(),
                            1.0,
                            0.0,
                        ),
                    }
                }
                Ok(Slot::Blank { .. }) => {}
                Err(_) => walk.skip(Unsupported::PathFailed),
            }
        }
    }

    fn emit_curve_scene(
        &mut self,
        key: u64,
        scene: &aqua_media::vector::CurveScene,
        physical: Rect,
        opacity: f32,
        walk: &mut Walk,
    ) -> bool {
        use aqua_media::vector::CurveOp;
        let mut stored = Vec::new();
        for (index, op) in scene.ops.iter().enumerate() {
            if let CurveOp::Paint(glyph) = op {
                let key = key ^ (index as u64 + 1).wrapping_mul(0x9e3779b97f4a7c15);
                let entry = match self.path_store.touch(&key) {
                    Some(entry) => entry,
                    None => self.path_store.insert_bounded(key, glyph),
                };
                let StoreLookup::Stored(entry) = entry else {
                    return false;
                };
                stored.push(entry);
            }
        }
        let bounds = scene.view_box;
        let mut scale = [physical.w / bounds.w, physical.h / bounds.h];
        if scene.contain {
            scale = [scale[0].min(scale[1]); 2];
        }
        let origin = [
            physical.x + (physical.w - bounds.w * scale[0]) * 0.5 - bounds.x * scale[0],
            physical.y + (physical.h - bounds.h * scale[1]) * 0.5 - bounds.y * scale[1],
        ];
        let linear = Linear2::scale(scene.unit * scale[0], scene.unit * scale[1]);
        walk.out.push(PaintCommand::PushClip(physical));
        walk.out.push(PaintCommand::PushOpacity(opacity));
        let mut glyphs = stored.into_iter();
        for op in &scene.ops {
            match op {
                CurveOp::PushOpacity(value) => walk.out.push(PaintCommand::PushOpacity(*value)),
                CurveOp::PopOpacity => walk.out.push(PaintCommand::PopOpacity),
                CurveOp::Paint(_) => {
                    let Some(entry) = glyphs.next() else {
                        unreachable!()
                    };
                    walk.out.push(PaintCommand::Slug(SlugRun {
                        ink: None,
                        store: PATH_STORE_HANDLE,
                        shimmer: None,
                        glyphs: vec![SlugInstance {
                            origin,
                            linear,
                            glyph: entry.index,
                            em_bounds: entry.em_bounds,
                            color: Oklch::WHITE,
                            clip: None,
                            opacity: 1.0,
                        }]
                        .into(),
                    }));
                    walk.report.curves += 1;
                }
            }
        }
        walk.out.push(PaintCommand::PopOpacity);
        walk.out.push(PaintCommand::PopClip);
        true
    }

    fn emit_curve_path(&mut self, raster: &super::vector::PathRaster, walk: &mut Walk) -> bool {
        use aqua_core::vector::VectorSource;
        let VectorSource::Drawing(drawing) = &raster.source else {
            return false;
        };
        let [path] = drawing.paths.as_slice() else {
            return false;
        };
        let unit = raster.width.max(raster.height) as f32;
        let stored = match self.path_store.touch(&raster.geometry_key) {
            Some(stored) => stored,
            None => match aqua_media::vector::curve_outline(path, unit) {
                Ok(Some(glyph)) => self.path_store.insert_bounded(raster.geometry_key, &glyph),
                Ok(None) | Err(_) => return false,
            },
        };
        match stored {
            StoreLookup::Stored(stored) => {
                walk.out.push(PaintCommand::Slug(SlugRun {
                    ink: None,
                    store: PATH_STORE_HANDLE,
                    shimmer: None,
                    glyphs: vec![SlugInstance {
                        origin: [raster.placement.x, raster.placement.y],
                        linear: Linear2::scale(unit, unit),
                        glyph: stored.index,
                        em_bounds: stored.em_bounds,
                        color: Oklch::WHITE,
                        clip: None,
                        opacity: 1.0,
                    }]
                    .into(),
                }));
                walk.report.curves += 1;
                true
            }
            StoreLookup::Blank => true,
            StoreLookup::Unsupported => false,
        }
    }

    fn emit_mesh(
        &mut self,
        bounds: Rect,
        corners: CornerRadii,
        mesh: &Arc<aqua_core::TriangleMesh>,
        style: &aqua_core::MeshStyle,
        scale: f32,
        walk: &mut Walk,
    ) {
        let (width, height) = (bounds.w.round() as u32, bounds.h.round() as u32);
        if width == 0 || height == 0 || mesh.vertices().is_empty() {
            return;
        }
        if mesh.vertices().len() / 3 > mesh::TRIANGLE_LIMIT {
            walk.skip(Unsupported::MeshTooLarge);
            return;
        }
        let key = ImageKey {
            asset: MESH_TAG | (mesh.id() & !MESH_TAG),
            frame: mesh::style_bits(style) as u32,
            width,
            height,
        };
        if let Some(previous) = self
            .meshes
            .get(&mesh.id())
            .copied()
            .filter(|old| *old != key)
        {
            self.spans.clear();
            self.residency.remove_image(&previous);
        }
        let slot = match self.residency.image_resident(&key) {
            Some(slot) => Ok(slot),
            None => {
                let pixels = mesh::rasterize(mesh, style, width, height);
                self.residency.image(key, &pixels)
            }
        };
        self.meshes.insert(mesh.id(), key);
        match slot {
            Ok(Slot::Resident(placement)) => {
                let radii = Radii::scaled(corners, scale).fitted(bounds);
                let uniform = radii.is_uniform();
                if !uniform {
                    walk.out.push(radii.clip(bounds));
                }
                push_image(
                    &mut walk.out,
                    &placement,
                    bounds,
                    full_source(),
                    1.0,
                    match uniform {
                        true => radii.max(),
                        false => 0.0,
                    },
                );
                if !uniform {
                    walk.out.push(PaintCommand::PopClip);
                }
            }
            _ => walk.skip(Unsupported::MeshFailed),
        }
    }

    fn drain_externals(&mut self) {
        let updates: Vec<ExternalUpdate> = self
            .externals
            .as_ref()
            .map(|receiver| receiver.try_iter().collect())
            .unwrap_or_default();
        if !updates.is_empty() {
            self.shimmer_cache = None;
        }
        for update in updates {
            self.apply_external(update);
        }
    }

    pub fn apply_external(&mut self, update: ExternalUpdate) {
        match update {
            ExternalUpdate::Image {
                layer,
                width,
                height,
                region,
                rgba,
            } => match region == whole_region(width, height) {
                true => self.register_rgba(layer, width, height, &rgba, || Arc::clone(&rgba)),
                false => self.patch_image(layer, region, &rgba),
            },
            ExternalUpdate::Monochrome { layer, image } => self.retain_image(layer, || {
                let (width, height) = image.dimensions();
                RetainedImage {
                    width,
                    height,
                    pixels: ImagePixels::Monochrome(image),
                }
            }),
            ExternalUpdate::Release { layer } => self.release_image(layer),
            ExternalUpdate::Transition(settings) => self.begin_transition(settings),
            #[cfg(windows)]
            ExternalUpdate::MonitorChanged => {
                if self
                    .text_window
                    .is_some_and(|hwnd| self.resolver.refresh_window(hwnd))
                {
                    self.reset();
                }
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            ExternalUpdate::DesktopText(text) => {
                self.desktop_text = text;
                if self.resolver.follow_desktop(text) {
                    self.reset_residency();
                }
            }
            ExternalUpdate::Clear(color) => {
                if self.clear != color {
                    self.clear = color;
                    self.forget_shown();
                }
            }
            ExternalUpdate::ReducedMotion(reduced) => self.set_reduced_motion(reduced),
        }
    }

    fn retire_reshaped_paths(&mut self) {
        let now = std::mem::take(&mut self.path_keys_now);
        let previous = std::mem::replace(&mut self.path_keys, now);
        if previous.len() != self.path_keys.len() {
            return;
        }
        previous
            .iter()
            .zip(self.path_keys.iter())
            .filter(|(old, new)| old != new && !self.path_keys.contains(old))
            .for_each(|(old, _)| {
                let previous_epoch = self.residency.eviction_epoch();
                self.residency.remove_vector(*old, VectorMode::Color);
                self.residency.remove_vector(*old, VectorMode::Mask);
                self.spans
                    .retire_path(*old, previous_epoch, self.residency.eviction_epoch());
            });
    }

    pub fn begin_transition(&mut self, settings: Settings) {
        if self.reduced_motion {
            return;
        }
        self.begun = Some(Pending {
            settings,
            seen: None,
        });
    }

    fn text_tone(&self) -> ToneCurve {
        match self.resolver.blend() {
            Some(TextBlend::InkMatched | TextBlend::Exact) => ToneCurve::EXACT,
            Some(TextBlend::Corrected(p)) => ToneCurve::new(
                p.gamma,
                if p.subpixel_rgb {
                    p.enhanced_contrast
                } else {
                    p.grayscale_enhanced_contrast
                },
            ),
            None => ToneCurve::native(),
        }
    }

    fn ink(&self, color: Oklch) -> Ink {
        match self.resolver.blend() {
            Some(TextBlend::InkMatched) => {
                let [r, g, b, _] = color.to_srgba();
                self.resolver.ink(aqua_graph::tone::luminance([r, g, b]))
            }
            Some(TextBlend::Corrected(_) | TextBlend::Exact) | None => Ink::Any,
        }
    }

    pub fn transition_active(&self) -> bool {
        self.transition.is_some() || self.begun.is_some()
    }

    pub fn needs_full_frame(&self) -> bool {
        self.transition_active() || !self.shown.is_known()
    }

    pub fn retain_frame(&mut self, commands: Vec<PaintCommand>) {
        if self.transition.is_some() {
            return;
        }
        let spent = match self.frame_region {
            None => self.shown.repaint(commands),
            Some(region) => {
                self.shown.patch(region, &commands);
                commands
            }
        };
        self.recycle(spent);
    }

    fn recycle(&mut self, mut spent: Vec<PaintCommand>) {
        spent.clear();
        if spent.capacity() > 1024 {
            spent.shrink_to(1024);
        }
        if spent.capacity() > self.spare_commands.capacity() {
            self.spare_commands = spent;
        }
    }

    fn adopt_previous(&mut self, current: &[PaintCommand], now: Instant) {
        let Some(pending) = self.begun.take() else {
            return;
        };
        let changed = self
            .shown
            .commands()
            .is_some_and(|previous| previous != current);
        match pending.resolve(changed, now) {
            Resolution::Start(settings) => {
                let previous = self
                    .shown
                    .commands()
                    .expect("invariant: a snapshot transition starts only from a shown frame")
                    .to_vec();
                self.transition = Some(Transition::begin(previous, settings));
            }
            Resolution::Wait(pending) => self.begun = Some(pending),
            Resolution::Expire => {}
        }
    }

    fn overlay_transition(
        &mut self,
        out: &mut Vec<PaintCommand>,
        surface: Rect,
        now: Instant,
    ) -> bool {
        let phase = self
            .transition
            .as_mut()
            .map(|transition| transition.advance(now));
        match (phase, self.transition.as_ref()) {
            (Some(Phase::Running(progress)), Some(transition)) => {
                transition.overlay(surface, progress, out);
                true
            }
            (Some(Phase::Finished), _) => {
                self.transition = None;
                false
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Pending {
    settings: Settings,
    seen: Option<Instant>,
}

enum Resolution {
    Start(Settings),
    Wait(Pending),
    Expire,
}

impl Pending {
    fn resolve(self, changed: bool, now: Instant) -> Resolution {
        let seen = self.seen.unwrap_or(now);
        match (
            now.saturating_duration_since(seen) >= self.settings.duration,
            changed,
        ) {
            (true, _) => Resolution::Expire,
            (false, true) => Resolution::Start(self.settings),
            (false, false) => Resolution::Wait(Pending {
                seen: Some(seen),
                ..self
            }),
        }
    }
}

fn is_translation(local: &Transform2D) -> bool {
    local.a == 1.0 && local.d == 1.0 && local.b == 0.0 && local.c == 0.0
}

fn snapped_nest(walk: &Walk, at: Affine, local: &Transform2D) -> Affine {
    let next = at.nested(*local);
    let translated =
        at.0.b == 0.0 && at.0.c == 0.0 && at.0.a == walk.base.0.a && at.0.d == walk.base.0.d;
    match translated && walk.placement.is_none() && is_translation(local) && next.finite() {
        true => Affine(Transform2D {
            tx: (next.0.tx + 0.5).floor(),
            ty: (next.0.ty + 0.5).floor(),
            ..next.0
        }),
        false => next,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Nesting {
    Transform,
    Clip,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScopeKind {
    Leaf,
    Open(Nesting),
    Close(Nesting),
}

fn scope_kind(item: &DisplayItem) -> ScopeKind {
    match item {
        DisplayItem::PushTransform(_) => ScopeKind::Open(Nesting::Transform),
        DisplayItem::PopTransform => ScopeKind::Close(Nesting::Transform),
        DisplayItem::PushClip { .. }
        | DisplayItem::PushRoundedClip { .. }
        | DisplayItem::PushPathClip { .. }
        | DisplayItem::PushContentMask { .. } => ScopeKind::Open(Nesting::Clip),
        DisplayItem::PopClip => ScopeKind::Close(Nesting::Clip),
        DisplayItem::PushOpacity(_)
        | DisplayItem::PushContentBlur { .. }
        | DisplayItem::PushTextColorMap(_)
        | DisplayItem::PushHslTextColorMap(_)
        | DisplayItem::PushHslTextShimmer(_)
        | DisplayItem::PushHslTextColor(_)
        | DisplayItem::PushTextOpacity(_)
        | DisplayItem::PushHslaTextSelection(_)
        | DisplayItem::PushSourceHslTextColor(_)
        | DisplayItem::PushQuadPulse(_)
        | DisplayItem::PushSpin(_) => ScopeKind::Open(Nesting::Other),
        DisplayItem::PopOpacity
        | DisplayItem::PopContentBlur
        | DisplayItem::PopTextColorMap
        | DisplayItem::PopHslTextColorMap
        | DisplayItem::PopHslTextColor
        | DisplayItem::PopTextOpacity
        | DisplayItem::PopHslaTextSelection
        | DisplayItem::PopSourceHslTextColor
        | DisplayItem::PopQuadPulse
        | DisplayItem::PopSpin => ScopeKind::Close(Nesting::Other),
        _ => ScopeKind::Leaf,
    }
}

fn patchable(item: &DisplayItem) -> bool {
    match scope_kind(item) {
        ScopeKind::Open(Nesting::Other) | ScopeKind::Close(Nesting::Other) => false,
        ScopeKind::Open(_) | ScopeKind::Close(_) => true,
        ScopeKind::Leaf => matches!(
            item,
            DisplayItem::Rect { .. }
                | DisplayItem::Quad { .. }
                | DisplayItem::BackgroundPaint { .. }
                | DisplayItem::HslaBorder { .. }
                | DisplayItem::Shadow { .. }
                | DisplayItem::HslaShadow { .. }
                | DisplayItem::SvgMask { .. }
                | DisplayItem::TransformedSvg { .. }
        ),
    }
}

fn patch_start(item: &DisplayItem) -> bool {
    patchable(item) && !matches!(scope_kind(item), ScopeKind::Close(_))
}

fn taints_span(item: &DisplayItem) -> bool {
    matches!(
        item,
        DisplayItem::PushHslTextShimmer(_)
            | DisplayItem::PushQuadPulse(_)
            | DisplayItem::PushSpin(_)
            | DisplayItem::External { .. }
            | DisplayItem::Shader { .. }
            | DisplayItem::Shape { .. }
    )
}

pub(super) fn fades_with_pulse(item: &DisplayItem) -> bool {
    matches!(
        item,
        DisplayItem::Text { .. }
            | DisplayItem::Image { .. }
            | DisplayItem::External { .. }
            | DisplayItem::Vector { .. }
            | DisplayItem::SvgMask { .. }
            | DisplayItem::TransformedSvg { .. }
            | DisplayItem::VectorPath { .. }
            | DisplayItem::TriangleMesh { .. }
            | DisplayItem::Shader { .. }
            | DisplayItem::Rect { .. }
            | DisplayItem::SrgbaRect { .. }
            | DisplayItem::Shadow { .. }
            | DisplayItem::HslaShadow { .. }
    )
}

fn needs_layer(commands: &[PaintCommand]) -> bool {
    !commands.iter().any(|command| matches!(command, PaintCommand::BackdropBlur(_)))
        && commands.iter().any(|command| matches!(command,
            PaintCommand::PushClip(_)
            | PaintCommand::PushCornerClip { .. }
            | PaintCommand::PushRoundedClip { .. }
            | PaintCommand::PushMask { .. }
            | PaintCommand::PushCustomEffect { .. }
            | PaintCommand::PushColorMatrix { .. }
            | PaintCommand::PushContentBlur { .. }
            | PaintCommand::Shadow(_)
            | PaintCommand::Glyphs(_)
        ))
}

fn transform_layer(out: &mut Vec<PaintCommand>, start: usize, transform: Transform2D) {
    if start < out.len() {
        let commands = out.split_off(start);
        out.push(PaintCommand::Transformed { transform, commands });
    }
}

fn lift_commands(commands: &mut [PaintCommand], lift: Transform2D) -> u32 {
    let linear = Linear2::of(lift);
    let scale = linear.scale_factor();
    let place = |bounds: Rect| {
        let center = lift.apply(bounds.center());
        Rect {
            x: center.x - bounds.w * 0.5,
            y: center.y - bounds.h * 0.5,
            ..bounds
        }
    };
    let mut approximated = 0;
    let wrap = |leaf: PaintCommand| match linear.is_identity() {
        true => leaf,
        false => PaintCommand::Linear {
            linear,
            leaf: Box::new(leaf),
        },
    };
    for command in commands.iter_mut() {
        let replacement = match command {
            PaintCommand::Quad(quad) => Some(wrap(PaintCommand::Quad(Quad {
                bounds: place(quad.bounds),
                ..*quad
            }))),
            PaintCommand::GradientQuad(item) => {
                let moved = place(item.quad.bounds);
                let (dx, dy) = (moved.x - item.quad.bounds.x, moved.y - item.quad.bounds.y);
                Some(wrap(PaintCommand::GradientQuad(GradientQuad {
                    quad: Quad {
                        bounds: moved,
                        ..item.quad
                    },
                    gradient: Gradient {
                        start: [item.gradient.start[0] + dx, item.gradient.start[1] + dy],
                        end: [item.gradient.end[0] + dx, item.gradient.end[1] + dy],
                        ..item.gradient
                    },
                })))
            }
            PaintCommand::Image(image) => Some(wrap(PaintCommand::Image(Image {
                bounds: place(image.bounds),
                ..*image
            }))),
            PaintCommand::Linear {
                linear: inner,
                leaf,
            } => {
                let mut moved = [(**leaf).clone()];
                approximated += lift_commands(&mut moved, lift);
                let [moved] = moved;
                Some(match moved {
                    PaintCommand::Linear { linear: outer, leaf } => PaintCommand::Linear {
                        linear: inner.then(outer),
                        leaf,
                    },
                    leaf => PaintCommand::Linear {
                        linear: *inner,
                        leaf: Box::new(leaf),
                    },
                })
            }
            PaintCommand::Transformed { transform, .. } => {
                *transform = transform.then(lift);
                None
            }
            PaintCommand::Glyphs(run) if !linear.is_identity() => Some(PaintCommand::Transformed {
                transform: lift,
                commands: vec![PaintCommand::Glyphs(run.clone())],
            }),
            PaintCommand::Glyphs(run) => {
                let shift = |rect: Rect| Rect {
                    x: rect.x + lift.tx,
                    y: rect.y + lift.ty,
                    ..rect
                };
                Some(PaintCommand::Glyphs(GlyphRun {
                    ink: run.ink.and_then(|ink| ink.transformed(lift)),
                    glyphs: run
                        .glyphs
                        .iter()
                        .map(|glyph| Glyph {
                            bounds: shift(glyph.bounds),
                            ..*glyph
                        })
                        .collect::<Vec<_>>()
                        .into(),
                    atlas: run.atlas,
                    coverage: run.coverage,
                }))
            }
            PaintCommand::Slug(run) => Some(PaintCommand::Slug(SlugRun {
                ink: run.ink.and_then(|ink| ink.transformed(lift)),
                store: run.store,
                shimmer: run.shimmer.map(|shimmer| {
                    let start = lift.apply(Point::new(shimmer.origin_x, 0.0)).x;
                    let end = lift
                        .apply(Point::new(
                            shimmer.origin_x + shimmer.inv_width.recip(),
                            0.0,
                        ))
                        .x;
                    SlugShimmer {
                        origin_x: start.min(end),
                        inv_width: (end - start).abs().recip(),
                        ..shimmer
                    }
                }),
                glyphs: run
                    .glyphs
                    .iter()
                    .map(|glyph| {
                        let origin = lift.apply(Point::new(glyph.origin[0], glyph.origin[1]));
                        SlugInstance {
                            origin: [origin.x, origin.y],
                            linear: glyph.linear.then(linear),
                            clip: glyph.clip.map(|clip| {
                                approximated += 1;
                                Rect::transform(clip, lift)
                            }),
                            ..*glyph
                        }
                    })
                    .collect::<Vec<_>>()
                    .into(),
            })),
            PaintCommand::Shadow(shadow) => {
                approximated += 1;
                let offset = linear.apply(shadow.offset);
                Some(PaintCommand::Shadow(Shadow {
                    bounds: Rect::transform(shadow.bounds, lift),
                    radius: shadow.radius * scale,
                    offset,
                    sigma: shadow.sigma * scale,
                    spread: shadow.spread * scale,
                    ..*shadow
                }))
            }
            PaintCommand::PushClip(rect) => {
                approximated += 1;
                Some(PaintCommand::PushClip(Rect::transform(*rect, lift)))
            }
            PaintCommand::PushRoundedClip { rect, radius } => {
                approximated += 1;
                Some(PaintCommand::PushRoundedClip {
                    rect: Rect::transform(*rect, lift),
                    radius: *radius * scale,
                })
            }
            PaintCommand::PushCornerClip { rect, radii } => {
                approximated += 1;
                Some(radii.scale(scale).clip(Rect::transform(*rect, lift)))
            }
            PaintCommand::PushMask { bounds, tiles } => {
                approximated += 1;
                Some(PaintCommand::PushMask {
                    bounds: Rect::transform(*bounds, lift),
                    tiles: tiles
                        .iter()
                        .map(|tile| aqua_graph::BlurMask {
                            bounds: Rect::transform(tile.bounds, lift),
                            ..*tile
                        })
                        .collect(),
                })
            }
            PaintCommand::PushContentBlur { bounds, radius } => {
                approximated += 1;
                Some(PaintCommand::PushContentBlur {
                    bounds: Rect::transform(*bounds, lift),
                    radius: *radius * scale,
                })
            }
            PaintCommand::PushColorMatrix { bounds, matrix } => {
                Some(PaintCommand::PushColorMatrix {
                    bounds: Rect::transform(*bounds, lift),
                    matrix: *matrix,
                })
            }
            PaintCommand::PushCustomEffect { bounds, spec } => {
                approximated += 1;
                let mut spec = spec.clone();
                spec.bounds = Rect::transform(spec.bounds, lift);
                Some(PaintCommand::PushCustomEffect {
                    bounds: Rect::transform(*bounds, lift),
                    spec,
                })
            }
            PaintCommand::BackdropBlur(blur) => {
                approximated += 1;
                Some(PaintCommand::BackdropBlur(BackdropBlur {
                    bounds: Rect::transform(blur.bounds, lift),
                    radius: blur.radius * scale,
                    corner_radius: blur.corner_radius * scale,
                    mask: blur.mask.map(|mask| aqua_graph::BlurMask {
                        bounds: Rect::transform(mask.bounds, lift),
                        ..mask
                    }),
                }))
            }
            _ => None,
        };
        if let Some(replacement) = replacement {
            *command = replacement;
        }
    }
    approximated
}

fn glyph_is_plain(glyph: &aqua_text::layout::LaidGlyph) -> bool {
    glyph.color_srgb.is_none() && glyph.color_hsla.is_none() && glyph.source_color_hsla.is_none()
}

fn record_lowering(stats: &RenderStats, report: &LowerReport, elapsed: std::time::Duration) {
    let nanos = u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX);
    stats.lower_ns.fetch_add(nanos, Ordering::Relaxed);
    stats.lower_max_ns.fetch_max(nanos, Ordering::Relaxed);
    stats
        .skipped_items
        .fetch_add(u64::from(report.unsupported()), Ordering::Relaxed);
    stats
        .commands
        .fetch_add(u64::from(report.commands), Ordering::Relaxed);
    stats
        .glyphs
        .fetch_add(u64::from(report.glyphs), Ordering::Relaxed);
    stats
        .atlas_created
        .fetch_add(u64::from(report.atlas_created), Ordering::Relaxed);
    stats
        .atlas_upload_bytes
        .fetch_add(report.atlas_upload_bytes, Ordering::Relaxed);
    stats
        .glyph_rasterized
        .fetch_add(u64::from(report.glyph_rasterized), Ordering::Relaxed);
    stats
        .slug_created
        .fetch_add(u64::from(report.slug_created), Ordering::Relaxed);
    stats
        .slug_upload_bytes
        .fetch_add(report.slug_upload_bytes, Ordering::Relaxed);
}

impl aqua_transport::Lowering for Lowering {
    fn retained_solids(&self) -> bool {
        !self.transition_active()
    }

    fn lower(&mut self, scene: &Scene, context: &LowerContext) -> Commands {
        let (commands, uploads, report) =
            self.commands(scene, context.size, context.scale, context.now);
        Commands {
            commands,
            uploads,
            unsupported: report.unsupported(),
            approximated: report.approximated,
            glyphs: report.glyphs,
            text_tone: self.text_tone(),
            layers: std::mem::take(&mut self.layers),
        }
    }

    fn repaints(&self) -> &[Repaint] {
        &self.repaints
    }

    fn advance_shimmer(
        &mut self,
        scene: &Scene,
        context: &LowerContext,
        plan: &mut FramePlan,
    ) -> bool {
        let unchanged = self.shimmer_cache.as_ref().is_some_and(|key| {
            key.scene == scene.revision()
                && key.size == context.size
                && key.scale == context.scale
                && key.repaints == self.repaints
                && key.fonts == self.fonts.revision()
        });
        if !unchanged || self.transition_active() {
            return false;
        }
        let has_shimmer = plan.passes.iter().any(|pass| {
            matches!(
                pass.kind,
                aqua_graph::PassKind::Slug {
                    shimmer: Some(_),
                    ..
                }
            )
        });
        if !has_shimmer || self.reduced_motion {
            return false;
        }
        let now_secs = context.now.as_secs_f64();
        self.shimmer.begin_frame();
        for pass in &mut plan.passes {
            if let aqua_graph::PassKind::Slug {
                shimmer: Some(shimmer),
                ..
            } = &mut pass.kind
            {
                shimmer.phase = self.shimmer.sample_key(
                    shimmer.key,
                    shimmer.delay_secs,
                    shimmer.duration_secs,
                    now_secs,
                );
            }
        }
        self.last_report.shimmering = self.shimmer.active();
        self.last_report.still_micros = self
            .shimmer
            .hold()
            .map(|seconds| (seconds * 1.0e6).ceil() as u64 + STILL_MARGIN_MICROS);
        self.shimmer.end_frame();
        self.last_now = context.now;
        true
    }

    fn lift_pulses(&mut self, lift: bool) {
        self.lift_pulses = lift;
    }

    fn sync(&mut self) {
        self.drain_externals();
    }

    fn reclaim(&mut self, commands: Vec<PaintCommand>) {
        self.retain_frame(commands);
    }

    fn device_recovered(&mut self) {
        if self.recovery.consume() {
            self.reset();
        }
    }

    fn release_uploads(&mut self) -> UploadBatch {
        let mut uploads = aqua_media::upload::upload_batch(self.residency.release_updates());
        uploads.textures.extend(self.slug_store.uploads().textures);
        let mut paths = self.path_store.uploads();
        for upload in &mut paths.textures {
            upload.handle = PATH_STORE_HANDLE;
        }
        uploads.textures.extend(paths.textures);
        uploads
    }

    fn trim(&mut self, request: TrimRequest) -> usize {
        match request {
            TrimRequest::IdleFrames(frames) => {
                self.spans.clear();
                self.run_cache.clear();
                self.slug_cache.clear();
                self.residency.trim_idle(frames)
            }
            TrimRequest::Everything => {
                let curves = self.slug_store.len() + self.path_store.len();
                self.spans.clear();
                self.run_cache.clear();
                self.vectors.clear();
                if self.transition.is_none() {
                    self.shown.forget();
                }
                self.slug_generation += 1;
                match self.transition.is_none() {
                    true => {
                        self.slug_store.release_resources();
                        self.path_store.release_resources();
                    }
                    false => {
                        self.slug_store.clear();
                        self.path_store.clear();
                    }
                }
                self.slug_cache.clear();
                self.fonts.lock().trim_caches();
                if let Some(stats) = &self.stats {
                    stats.slug_bytes.store(
                        self.slug_store.resident_bytes() + self.path_store.resident_bytes(),
                        Ordering::Relaxed,
                    );
                }
                curves + self.residency.trim_idle(0)
            }
        }
    }
}

#[cfg(test)]
mod reduced_motion_tests {
    use super::*;
    use aqua_core::geometry::{CornerRadii, Insets, Rect};
    use aqua_core::scene::{HslTextColorMap, HslTextShimmer, QuadPulse, Spin};
    use aqua_core::{HslTextColor, Oklch, Point, Size};
    use aqua_protocol::Instant;
    use aqua_scene::Scene;
    use std::time::Duration;

    fn continuous_effects_scene() -> Scene {
        let mut scene = Scene::new();
        for item in [
            DisplayItem::PushSpin(Spin {
                center: Point::new(50.0, 50.0),
                period_ms: 1000,
            }),
            DisplayItem::Quad {
                bounds: Rect::from_edges(20.0, 20.0, 80.0, 80.0),
                fill: Oklch::from_hex("#ffffff").unwrap(),
                corners: CornerRadii::default(),
                border_widths: Insets::uniform(0.0),
                border_color: Oklch::TRANSPARENT,
                dashed: false,
            },
            DisplayItem::PopSpin,
            DisplayItem::PushQuadPulse(QuadPulse {
                start_ms: 0,
                period_ms: 1000,
                min_opacity: 0.2,
            }),
            DisplayItem::Quad {
                bounds: Rect::from_edges(100.0, 20.0, 160.0, 80.0),
                fill: Oklch::from_hex("#ffaa00").unwrap(),
                corners: CornerRadii::default(),
                border_widths: Insets::uniform(0.0),
                border_color: Oklch::TRANSPARENT,
                dashed: false,
            },
            DisplayItem::PopQuadPulse,
            DisplayItem::PushHslTextShimmer(HslTextShimmer {
                key: 7,
                map: HslTextColorMap {
                    bounds: Rect::from_edges(20.0, 100.0, 200.0, 140.0),
                    phase: 0.0,
                    target: HslTextColor {
                        hue_degrees: 0.0,
                        saturation: 0.0,
                        lightness: 1.0,
                        alpha: 1.0,
                    },
                    spread: 35.0,
                },
                delay: Duration::ZERO,
                duration: Duration::from_secs(1),
            }),
            DisplayItem::PopHslTextColorMap,
        ] {
            scene.insert(item);
        }
        scene
    }

    #[test]
    fn reduced_motion_freezes_spin_pulse_and_shimmer_across_timestamps() {
        let scene = continuous_effects_scene();
        let size = Size::new(240.0, 160.0);
        let mut lowering = Lowering::new(SharedFonts::new_lazy(), SharedRuns::new())
            .with_reduced_motion(true);

        let (cmds_t0, _, report_t0) =
            lowering.commands(&scene, size, 1.0, Instant::from_secs_f64(0.0));
        let (cmds_t1, _, report_t1) =
            lowering.commands(&scene, size, 1.0, Instant::from_secs_f64(0.35));
        let (cmds_t2, _, report_t2) =
            lowering.commands(&scene, size, 1.0, Instant::from_secs_f64(0.75));

        assert!(!report_t0.animated());
        assert!(!report_t0.spinning);
        assert!(!report_t0.pulsing);
        assert!(!report_t0.shimmering);
        assert!(!report_t1.animated());
        assert!(!report_t2.animated());
        assert_eq!(cmds_t0, cmds_t1);
        assert_eq!(cmds_t1, cmds_t2);

        // Resuming full motion via ExternalUpdate::ReducedMotion(false) re-enables animation
        lowering.apply_external(ExternalUpdate::ReducedMotion(false));
        let (live_t0, _, live_report_t0) =
            lowering.commands(&scene, size, 1.0, Instant::from_secs_f64(1.0));
        let (live_t1, _, live_report_t1) =
            lowering.commands(&scene, size, 1.0, Instant::from_secs_f64(1.35));

        assert!(live_report_t0.animated());
        assert!(live_report_t0.spinning);
        assert!(live_report_t0.pulsing);
        assert!(live_report_t0.shimmering);
        assert!(live_report_t1.animated());
        assert_ne!(live_t0, live_t1);
    }
}

#[cfg(test)]
mod span_revision_tests {
    use super::*;
    use aqua_core::geometry::{CornerRadii, Insets, Rect};
    use aqua_core::{NodeId, Oklch, Size, Transform2D};
    use aqua_protocol::Instant;
    use aqua_scene::Scene;

    fn test_quad(x: f32, y: f32, shade: u8) -> DisplayItem {
        DisplayItem::Quad {
            bounds: Rect {
                x,
                y,
                w: 16.0,
                h: 12.0,
            },
            corners: CornerRadii::uniform(2.0),
            fill: Oklch::from_srgb8(shade, 40, 90, 1.0),
            border_widths: Insets::uniform(1.0),
            border_color: Oklch::from_srgb8(200, 200, 200, 1.0),
            dashed: false,
        }
    }

    fn build_span_scene(span_count: usize, items_per_span: usize) -> (Scene, NodeId, Vec<(NodeId, Vec<NodeId>)>) {
        let mut scene = Scene::new();
        let active = scene.insert(test_quad(0.0, 0.0, 1));
        let mut spans = Vec::with_capacity(span_count);
        for s in 0..span_count {
            let open = scene.insert(DisplayItem::PushTransform(Transform2D::translate(
                (s % 16) as f32 * 24.0,
                20.0 + (s / 16) as f32 * 20.0,
            )));
            let mut items = Vec::with_capacity(items_per_span);
            for i in 0..items_per_span {
                items.push(scene.insert(test_quad(i as f32 * 2.0, 0.0, (i as u8).wrapping_mul(9))));
            }
            scene.insert(DisplayItem::PopTransform);
            spans.push((open, items));
        }
        (scene, active, spans)
    }

    #[test]
    fn clean_replay_advances_revision_and_avoids_wraparound_misses() {
        let (mut scene, active, spans) = build_span_scene(8, 20);
        let size = Size::new(800.0, 600.0);
        let mut lowering = Lowering::new(SharedFonts::new_lazy(), SharedRuns::new());

        let (cmds, _, _) = lowering.commands(&scene, size, 1.0, Instant::ZERO);
        lowering.retain_frame(cmds);
        let initial_rev = scene.revision();
        for &(open, _) in &spans {
            let entry = lowering.spans.get(open).expect("span cached");
            assert_eq!(entry.revision, initial_rev);
        }

        let total_edits = 4_200usize;
        for step in 1..=total_edits {
            scene.update(active, test_quad(0.0, 0.0, (step % 250) as u8));
            let replays_before = lowering.span_replays();
            let (cmds, _, _) = lowering.commands(&scene, size, 1.0, Instant::ZERO);
            lowering.retain_frame(cmds);
            assert_eq!(
                lowering.span_replays(),
                replays_before + spans.len() as u64,
                "step {step} should replay all unmodified spans"
            );
        }

        assert_eq!(
            lowering.span_misses[6], 0,
            "unmodified spans must not suffer change-log wraparound misses"
        );
        let final_rev = scene.revision();
        for &(open, _) in &spans {
            let entry = lowering.spans.get(open).expect("span still cached");
            assert_eq!(entry.revision, final_rev);
        }

        let mut fresh = Lowering::new(SharedFonts::new_lazy(), SharedRuns::new());
        let (expected, _, _) = fresh.commands(&scene, size, 1.0, Instant::ZERO);
        let (actual, _, _) = lowering.commands(&scene, size, 1.0, Instant::ZERO);
        assert_eq!(actual, expected);
    }

    #[test]
    fn patched_replay_preserves_entry_revision_for_subsequent_frames() {
        let (mut scene, active, spans) = build_span_scene(2, 20);
        let (patched_span, ref patched_items) = spans[0];
        let (clean_span, _) = spans[1];
        let target_leaf = patched_items[5];
        let size = Size::new(800.0, 600.0);
        let mut lowering = Lowering::new(SharedFonts::new_lazy(), SharedRuns::new());

        // Record initial spans
        let (cmds, _, _) = lowering.commands(&scene, size, 1.0, Instant::ZERO);
        lowering.retain_frame(cmds);
        let recorded_rev = scene.revision();
        assert_eq!(lowering.spans.get(patched_span).unwrap().revision, recorded_rev);
        assert_eq!(lowering.spans.get(clean_span).unwrap().revision, recorded_rev);

        // Mutate one leaf inside patched_span; clean_span stays clean
        scene.update(target_leaf, test_quad(10.0, 4.0, 240));
        let (patched_cmds, _, _) = lowering.commands(&scene, size, 1.0, Instant::ZERO);
        lowering.retain_frame(patched_cmds.clone());

        assert_eq!(
            lowering.spans.get(patched_span).unwrap().revision,
            recorded_rev,
            "patched replay must keep original entry.revision"
        );
        assert_eq!(
            lowering.spans.get(clean_span).unwrap().revision,
            scene.revision(),
            "clean replay must advance entry.revision"
        );

        let mut fresh = Lowering::new(SharedFonts::new_lazy(), SharedRuns::new());
        let (expected, _, _) = fresh.commands(&scene, size, 1.0, Instant::ZERO);
        assert_eq!(patched_cmds, expected);

        // On the next frame, an unrelated edit occurs; patched_span must still detect
        // target_leaf as dirty and must not replay stale unpatched commands.
        scene.update(active, test_quad(0.0, 0.0, 99));
        let (next_cmds, _, _) = lowering.commands(&scene, size, 1.0, Instant::ZERO);
        lowering.retain_frame(next_cmds.clone());
        assert_eq!(
            lowering.spans.get(patched_span).unwrap().revision,
            recorded_rev
        );
        assert_eq!(
            lowering.spans.get(clean_span).unwrap().revision,
            scene.revision()
        );

        let mut fresh2 = Lowering::new(SharedFonts::new_lazy(), SharedRuns::new());
        let (expected2, _, _) = fresh2.commands(&scene, size, 1.0, Instant::ZERO);
        assert_eq!(next_cmds, expected2);
    }
}
