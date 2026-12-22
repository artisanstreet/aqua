//! Retained UI tree: stable node identities, parent/child structure, dirty
//! flags, Taffy layout integration, and scene emission.
//!
//! Update model (binding contract for the reactive owner, the macro-side
//! element builders, and the facade host):
//!
//! - Mount once: [`UiTree::mount_spec`] builds retained nodes from a
//!   [`NodeSpec`] descriptor tree. Afterwards updates are targeted and
//!   in place — handling an event mutates affected nodes and marks them
//!   dirty. A full remount happens only on structural replacement, never
//!   per signal.
//! - The macro-side `Element` type (macro agent's `element.rs`) converts into
//!   [`NodeSpec`] (`kind` + `style` + `key` + `children`; plain data, no
//!   closures). Dynamic behavior binds separately: effects and event actions
//!   reference stable [`NodeId`]s, never rebuilt subtrees.
//! - Reactive bindings enqueue [`UiCommand`]s (shared command queue). The
//!   tree drains the queue at the start of [`UiTree::compute_layout`], so
//!   effects observe a coherent committed layout and never reenter the tree:
//!   there is no `RefCell`, all methods take `&mut self`, painter and action
//!   callbacks receive data only (they cannot reach back into the tree).
//!   Callbacks notify the host (channels/signals); tree mutations flow back
//!   as [`UiCommand`]s at the next boundary.
//! - Keyed reconciliation ([`UiTree::sync_children`]) reuses nodes by stable
//!   key across insert/remove/reorder, so per-row effect scopes (reactive
//!   owner, keyed by [`NodeId`]) and editing state survive structural updates.
//! - Text editing state lives in `aqua-text` types (`TextModel` for static
//!   labels, `TextEditor` for editable nodes): grapheme-safe by construction,
//!   with undo/IME owned by the editor.
//!
//! Interface for element mount (macro agent): [`NodeSpec`], [`UiTree`]
//! create methods ([`UiTree::mount_spec`], [`UiTree::insert_spec`]),
//! update methods ([`UiTree::set_text`], [`UiTree::set_style`],
//! [`UiTree::scroll_to`], [`UiTree::set_focused`], [`UiTree::drain_commands`]
//! via [`UiTree::push_command`]), and event registration
//! ([`UiTree::set_action_callback`], fired by event dispatch in `events.rs`).

pub mod interaction;

use aqua_text::document::SelectionBinding;
use aqua_text::{StyledSpan, TextStyle};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use aqua_core::{
    media_layer, Arena, CollectionSemantics, DisplayItem, NodeId, Oklch, Point, RawId, Rect, Role,
    SemanticNode, Size, TextRun, Transform2D, ViewportId,
};
use aqua_text::{LineMode, Selection, TextEditor, TextModel};
use taffy::{AvailableSpace, LayoutInput, TaffyTree};

use crate::layout::TextMeasurer;
use crate::style::{LayoutStyle, Paint};

pub type PrepaintCallback = Box<dyn Fn(&UiTree, NodeId)>;

pub type ObserveCallback = Box<dyn Fn(&UiTree, NodeId)>;

/// Keyed-identity marker for reconciliation. Keys hash to `u64` with a fixed
/// seed so equal keys match within and across runs.
pub type KeyHash = u64;

enum KeySlot {
    One(NodeId),
    Many(Vec<NodeId>),
    Unordered(Vec<NodeId>),
}

impl KeySlot {
    fn push(&mut self, id: NodeId) {
        match self {
            Self::One(first) => *self = Self::Many(vec![*first, id]),
            Self::Many(ids) | Self::Unordered(ids) => ids.push(id),
        }
    }

    fn mount(&mut self, id: NodeId) {
        match self {
            Self::One(first) => *self = Self::Unordered(vec![*first, id]),
            Self::Many(ids) => {
                let mut ids = std::mem::take(ids);
                ids.push(id);
                *self = Self::Unordered(ids);
            }
            Self::Unordered(ids) => ids.push(id),
        }
    }

    fn unmount(&mut self, id: NodeId) -> bool {
        match self {
            Self::One(only) => return *only == id,
            Self::Many(ids) | Self::Unordered(ids) => {
                ids.retain(|listed| *listed != id);
                if let [only] = ids.as_slice() {
                    *self = Self::One(*only);
                }
            }
        }
        false
    }

    fn first(&self) -> NodeId {
        match self {
            Self::One(id) => *id,
            Self::Many(ids) | Self::Unordered(ids) => ids[0],
        }
    }

    fn last(&self) -> NodeId {
        match self {
            Self::One(id) => *id,
            Self::Many(ids) | Self::Unordered(ids) => ids[ids.len() - 1],
        }
    }

    fn to_vec(&self) -> Vec<NodeId> {
        match self {
            Self::One(id) => vec![*id],
            Self::Many(ids) | Self::Unordered(ids) => ids.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BodyFrame {
    pub outer: Rect,
    pub content_width: f32,
    pub lead: f32,
}

pub(crate) struct RowStand {
    node: taffy::NodeId,
    available: taffy::geometry::Size<AvailableSpace>,
    unseated: HashSet<NodeId>,
}

/// Hash a user key with a fixed seed (deterministic within and across runs).
#[must_use]
pub fn hash_key(key: impl Hash) -> KeyHash {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut h);
    h.finish()
}

/// Text backing store. Static labels hold a [`TextModel`] (no editing
/// machinery allocated); editable nodes hold a [`TextEditor`] (grapheme-safe
/// ops, selection, IME preedit, bounded undo). Exactly one is present.
pub enum TextBacking {
    /// Read-only content (selection state lives in [`TextContent::selection`]).
    Static(TextModel),
    /// Editable content (selection/undo/IME owned by the editor).
    Editable(Box<TextEditor>),
}

/// Text node content and editing state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextAppearance {
    pub selection: Oklch,
    pub caret: Oklch,
    pub caret_width: f32,
    pub ime_underline: Oklch,
    pub ime_underline_width: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HslTextAppearance {
    pub selection: aqua_core::BackgroundPaint,
    pub caret: aqua_core::Hsla,
    pub caret_width: f32,
    pub ime_underline: aqua_core::Hsla,
    pub ime_underline_width: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextInlineGlyph {
    pub byte: usize,
    pub size: f32,
    pub intrinsic: Option<(f32, f32)>,
    pub source: aqua_core::vector::VectorSource,
}

pub(crate) fn valid_text_opacity(
    text: &str,
    ranges: &[aqua_core::scene::TextOpacityRange],
) -> bool {
    let mut previous_end = 0;
    ranges.iter().all(|range| {
        let valid = range.bytes.start >= previous_end
            && range.bytes.start < range.bytes.end
            && range.bytes.end <= text.len()
            && text.is_char_boundary(range.bytes.start)
            && text.is_char_boundary(range.bytes.end)
            && range.opacity.is_finite()
            && (0.0..=1.0).contains(&range.opacity);
        previous_end = range.bytes.end;
        valid
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextInlinePaint {
    pub bytes: std::ops::Range<usize>,
    pub content: TextInlinePaintContent,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TextInlinePaintContent {
    Svg {
        source: std::sync::Arc<str>,
        tint: Option<aqua_core::Hsla>,
    },
    FixedSvg {
        source: std::sync::Arc<str>,
        tint: Option<aqua_core::Hsla>,
        size: f32,
        intrinsic: Option<(f32, f32)>,
    },
    Swatch {
        fill: aqua_core::Hsla,
        edge: aqua_core::Hsla,
        centered: bool,
    },
    Image {
        image: aqua_core::ImageRef,
        roundness: f32,
        rings: std::sync::Arc<[TextInlineRing]>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextInlineRing {
    pub inset: f32,
    pub top: aqua_core::Hsla,
    pub bottom: aqua_core::Hsla,
}

pub trait NativeTextModel {
    fn paint_revision(&self) -> Option<u64>;
    fn matches_text(&self, text: &str) -> bool;
    fn selected_bytes(&self) -> Option<std::ops::Range<usize>>;
    fn clipboard_text(&self, selected: &str) -> String {
        selected.to_owned()
    }
    fn replace_utf16(&self, text: &str, selected: Option<std::ops::Range<usize>>);
    fn replace_all(&self, text: &str);
}

pub struct TextContent {
    pub text_style: TextStyle,
    pub spans: Vec<StyledSpan>,
    pub inline_glyphs: Vec<TextInlineGlyph>,
    pub inline_paints: Vec<TextInlinePaint>,
    pub text_opacity: std::sync::Arc<[aqua_core::scene::TextOpacityRange]>,
    pub selection_source: Option<SelectionBinding>,
    pub interaction_ranges: Vec<aqua_text::TextInteractionRange>,
    pub selection_auto_scroll: bool,
    pub text_appearance: Option<TextAppearance>,
    pub hsl_text_appearance: Option<HslTextAppearance>,
    pub external_text_input: bool,
    pub native_text_model: Option<Rc<dyn NativeTextModel>>,
    pub viewport_scroll_max: Option<(f32, f32)>,
    pub follow_text_caret: bool,
    /// Content store.
    pub backing: TextBacking,
    /// Font size in logical px.
    pub font_size: f32,
    /// Text color.
    pub color: Oklch,
    /// Whether a static label can be selected (editing implies selection).
    pub selectable: bool,
    /// Selection for static labels (`None` = caret-less, unselected).
    pub selection: Option<Selection>,
    /// Static-label wrapping (`editable` nodes follow their [`LineMode`]).
    pub wrap: bool,
    /// Password masking (masked bullets for measure/display).
    pub password: bool,
    pub purpose: aqua_core::TextPurpose,
    /// Placeholder hint shown when an editable node is empty. Display-only:
    /// committed text stays empty, caret/selection indexes are unaffected,
    /// and the placeholder never enters input copy/submit paths. Ignored for
    /// static labels. Shown unmasked even in password fields (standard hint
    /// behavior); IME preedit takes precedence while composing.
    pub placeholder: String,
    pub overflow: Option<aqua_text::overflow::OverflowMode>,
    pub placeholder_color: Option<Oklch>,
    pub hsla_placeholder_color: Option<aqua_core::Hsla>,
    pub hsl_placeholder_color: Option<aqua_core::HslTextColor>,
}

impl TextContent {
    pub fn effective_text_style(&self) -> TextStyle {
        self.effective_text_style_scaled(1.0)
    }

    pub fn effective_text_style_scaled(&self, text_scale: f32) -> TextStyle {
        let scale = if text_scale.is_finite() && text_scale > 0.0 {
            text_scale
        } else {
            1.0
        };
        let mut style = self.text_style.clone();
        let scaled_size = self.font_size * scale;
        let ratio = scaled_size / style.size_px.max(0.01);
        style.size_px = scaled_size;
        style.line_height_px *= ratio;
        if self.is_placeholder() {
            if let Some(color) = self.hsl_placeholder_color {
                style.hsl_color = Some([
                    color.hue_degrees,
                    color.saturation,
                    color.lightness,
                    color.alpha,
                ]);
                style.hsla_color = None;
            } else if let Some(color) = self.hsla_placeholder_color {
                style.hsl_color = None;
                style.hsla_color = Some([color.h, color.s, color.l, color.a]);
            } else if self.placeholder_color.is_some() {
                style.hsla_color = None;
                style.hsl_color = None;
            }
        }
        style
    }

    pub fn shaping_spans_scaled(&self, text_scale: f32) -> Vec<StyledSpan> {
        let spans = self.shaping_spans();
        if spans.is_empty()
            || !text_scale.is_finite()
            || text_scale <= 0.0
            || (text_scale - 1.0).abs() < f32::EPSILON
        {
            return spans.to_vec();
        }
        spans
            .iter()
            .cloned()
            .map(|mut span| {
                span.style.size_px *= text_scale;
                span.style.line_height_px *= text_scale;
                span
            })
            .collect()
    }

    pub fn shaping_spans(&self) -> &[StyledSpan] {
        let source = self.text();
        let composing =
            matches!(&self.backing, TextBacking::Editable(editor) if editor.is_composing());
        if !self.password
            && (!composing || self.external_text_input)
            && !self.is_placeholder()
            && self.spans.iter().map(|span| span.text.len()).sum::<usize>() == source.len()
            && self
                .spans
                .iter()
                .flat_map(|span| span.text.chars())
                .eq(source.chars())
        {
            &self.spans
        } else {
            &[]
        }
    }

    /// Static label: model-backed, no editing machinery.
    pub fn label(text: impl Into<String>) -> Self {
        Self {
            backing: TextBacking::Static(TextModel::new(text)),
            text_style: TextStyle {
                size_px: 14.0,
                line_height_px: 16.8,
                ..Default::default()
            },
            spans: Vec::new(),
            inline_glyphs: Vec::new(),
            inline_paints: Vec::new(),
            text_opacity: Default::default(),
            selection_source: None,
            interaction_ranges: Vec::new(),
            selection_auto_scroll: true,
            text_appearance: None,
            hsl_text_appearance: None,
            external_text_input: false,
            native_text_model: None,
            viewport_scroll_max: None,
            follow_text_caret: false,
            font_size: 14.0,
            color: Oklch::WHITE,
            selectable: false,
            selection: None,
            wrap: false,
            password: false,
            purpose: aqua_core::TextPurpose::Plain,
            placeholder: String::new(),
            overflow: None,
            placeholder_color: None,
            hsla_placeholder_color: None,
            hsl_placeholder_color: None,
        }
    }

    /// Editable node: editor-backed.
    pub fn editable(text: impl Into<String>, multiline: bool) -> Self {
        Self {
            backing: TextBacking::Editable(Box::new(TextEditor::with_text(
                &text.into(),
                if multiline {
                    LineMode::Multi
                } else {
                    LineMode::Single
                },
            ))),
            text_style: TextStyle {
                size_px: 14.0,
                line_height_px: 16.8,
                ..Default::default()
            },
            spans: Vec::new(),
            inline_glyphs: Vec::new(),
            inline_paints: Vec::new(),
            text_opacity: Default::default(),
            selection_source: None,
            interaction_ranges: Vec::new(),
            selection_auto_scroll: true,
            text_appearance: None,
            hsl_text_appearance: None,
            external_text_input: false,
            native_text_model: None,
            viewport_scroll_max: None,
            follow_text_caret: false,
            font_size: 14.0,
            color: Oklch::WHITE,
            selectable: true,
            selection: None,
            wrap: multiline,
            password: false,
            purpose: aqua_core::TextPurpose::Plain,
            placeholder: String::new(),
            overflow: None,
            placeholder_color: None,
            hsla_placeholder_color: None,
            hsl_placeholder_color: None,
        }
    }

    /// Committed text (without IME preedit).
    #[must_use]
    pub fn text(&self) -> &str {
        match &self.backing {
            TextBacking::Static(m) => m.text(),
            TextBacking::Editable(e) => e.text(),
        }
    }

    /// Display text: committed text plus active IME preedit for editable
    /// nodes, masked per char when [`TextContent::password`] is set — except
    /// the placeholder (see [`TextContent::is_placeholder`]), which shows
    /// unmasked. This is what measurement and the text provider shape.
    #[must_use]
    pub fn display_text(&self) -> String {
        if self.is_placeholder() {
            return self.placeholder.clone();
        }
        let s = match &self.backing {
            TextBacking::Static(m) => m.text().to_string(),
            TextBacking::Editable(e) => e.display_text(),
        };
        if self.password {
            s.chars().map(|_| '•').collect()
        } else {
            s
        }
    }

    /// Whether the placeholder is currently shown: editable node, empty
    /// committed text, no active IME preedit, non-empty placeholder.
    /// Renderers use this flag for distinct muted styling. The backing model
    /// stays empty, so caret/selection indexes and copy/submit paths are
    /// unaffected — the placeholder exists only in [`TextContent::display_text`].
    #[must_use]
    pub fn is_placeholder(&self) -> bool {
        if !self.is_editable() || self.placeholder.is_empty() {
            return false;
        }
        match &self.backing {
            TextBacking::Static(_) => false,
            TextBacking::Editable(e) => e.text().is_empty() && !e.is_composing(),
        }
    }

    /// Content revision (bumps on every mutation; feeds `TextRun.revision`).
    #[must_use]
    pub fn revision(&self) -> u64 {
        match &self.backing {
            TextBacking::Static(m) => m.revision(),
            TextBacking::Editable(e) => e.revision(),
        }
    }

    /// Whether lines wrap at the available width.
    #[must_use]
    pub fn multiline(&self) -> bool {
        match &self.backing {
            TextBacking::Static(_) => self.wrap,
            TextBacking::Editable(e) => e.line_mode() == LineMode::Multi,
        }
    }

    /// Replace content, preserving editor state (caret clamps, undo records).
    pub fn set_text(&mut self, text: &str) {
        if self.text() != text {
            self.spans.clear();
        }
        match &mut self.backing {
            TextBacking::Static(m) => m.set_text(text),
            TextBacking::Editable(e) => e.set_text(text),
        }
        if let Some(sel) = &mut self.selection {
            sel.clamp(text.len());
        }
    }

    /// Insert at the caret (editable only). Returns `false` for static text.
    pub fn insert_at_caret(&mut self, s: &str) -> bool {
        match &mut self.backing {
            TextBacking::Static(_) => false,
            TextBacking::Editable(e) => {
                e.insert(s);
                true
            }
        }
    }

    /// Delete the grapheme before the caret (editable only).
    pub fn delete_backward(&mut self) -> bool {
        match &mut self.backing {
            TextBacking::Static(_) => false,
            TextBacking::Editable(e) => e.delete_backward(),
        }
    }

    /// Delete the grapheme after the caret (editable only).
    pub fn delete_forward(&mut self) -> bool {
        match &mut self.backing {
            TextBacking::Static(_) => false,
            TextBacking::Editable(e) => e.delete_forward(),
        }
    }

    /// Move the caret one grapheme, optionally extending the selection.
    pub fn move_caret(&mut self, left: bool, extend: bool) -> bool {
        match &mut self.backing {
            TextBacking::Static(_) => false,
            TextBacking::Editable(e) => {
                if left {
                    e.move_left(extend);
                } else {
                    e.move_right(extend);
                }
                true
            }
        }
    }

    /// Current caret byte offset (editor caret, or static selection caret).
    #[must_use]
    pub fn caret(&self) -> Option<usize> {
        match &self.backing {
            TextBacking::Static(_) => self.selection.map(|s| s.caret),
            TextBacking::Editable(e) => Some(e.selection().caret),
        }
    }

    /// Whether this node hosts editing machinery.
    #[must_use]
    pub fn is_editable(&self) -> bool {
        matches!(self.backing, TextBacking::Editable(_))
    }
}

impl fmt::Debug for TextContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextContent")
            .field("text", &self.text())
            .field("font_size", &self.font_size)
            .field("editable", &self.is_editable())
            .finish()
    }
}

#[derive(Debug, Clone, Default)]
#[repr(C)]
pub struct BoxContent {
    materialized: std::cell::OnceCell<Box<Paint>>,
    paint: crate::style::PaintValue,
}

impl PartialEq for BoxContent {
    fn eq(&self, other: &Self) -> bool {
        self.paint == other.paint
    }
}

impl BoxContent {
    #[must_use]
    pub fn new(paint: Paint) -> Self {
        let mut content = Self::default();
        content.set_paint(paint);
        content
    }

    #[must_use]
    pub fn paint(&self) -> &Paint {
        match &self.paint {
            crate::style::PaintValue::Empty => default_paint(),
            crate::style::PaintValue::Styled(paint) => paint,
            crate::style::PaintValue::Solid(_) | crate::style::PaintValue::Srgba(_) => self
                .materialized
                .get_or_init(|| Box::new(self.paint.resolve())),
        }
    }

    pub(crate) fn paint_ref(&self) -> std::borrow::Cow<'_, Paint> {
        match &self.paint {
            crate::style::PaintValue::Empty => std::borrow::Cow::Borrowed(default_paint()),
            crate::style::PaintValue::Styled(paint) => std::borrow::Cow::Borrowed(paint),
            crate::style::PaintValue::Solid(_) | crate::style::PaintValue::Srgba(_) => {
                std::borrow::Cow::Owned(self.paint.resolve())
            }
        }
    }

    pub fn plain_paint(&self) -> bool {
        self.paint.is_plain()
    }

    pub fn srgba(&self) -> Option<aqua_core::Srgba8> {
        self.paint.srgba()
    }

    fn set_srgba(&mut self, fill: aqua_core::Srgba8) -> bool {
        let changed = self.paint.set_srgba(fill);
        if changed {
            self.materialized.take();
        }
        changed
    }

    fn set_fill(&mut self, fill: Option<Oklch>) -> bool {
        let changed = self.paint.set_fill(fill);
        if changed {
            self.materialized.take();
        }
        changed
    }

    pub fn set_paint(&mut self, paint: Paint) {
        let paint = crate::style::PaintValue::from(paint);
        if self.paint != paint {
            self.paint = paint;
            self.materialized.take();
        }
    }
}

fn set_fill_slot(slot: &mut Option<Box<Paint>>, fill: Option<Oklch>) -> bool {
    match slot {
        Some(paint) if paint.fill == fill => false,
        Some(paint) => {
            paint.fill = fill;
            if fill.is_none() && **paint == Paint::default() {
                *slot = None;
            }
            true
        }
        None => match fill {
            Some(fill) => {
                *slot = Some(Box::new(Paint {
                    fill: Some(fill),
                    ..Paint::default()
                }));
                true
            }
            None => false,
        },
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaContent {
    pub image: Option<aqua_core::ImageRef>,
    pub opacity: f32,
    pub fit: aqua_core::image::ImageFit,
    pub position: Point,
    pub source: Rect,
}

impl Default for MediaContent {
    fn default() -> Self {
        Self {
            image: None,
            opacity: 1.0,
            fit: aqua_core::image::ImageFit::Fill,
            position: Point::new(0.5, 0.5),
            source: Rect::from_edges(0.0, 0.0, 1.0, 1.0),
        }
    }
}

/// Scroll viewport state. Content size is derived from laid-out children.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ScrollContent {
    /// Current scroll offset in logical units (clamped to content).
    pub offset: Point,
}

/// Canvas custom-drawing binding. The painter callback receives the committed
/// logical bounds and returns scene ops to splice at this position; it cannot
/// reach back into the tree (no reentrancy by signature). The callback lives
/// in a registry ([`UiTree::set_canvas_painter`]) so nodes stay plain data.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CanvasContent {
    /// Registered painter (`None` = reserve layout space, emit nothing).
    pub painter: Option<u64>,
}

/// Custom draw callback: committed logical bounds in, scene ops out.
pub type CanvasPaintCallback = Box<dyn Fn(Rect) -> Vec<DisplayItem>>;

pub type ContextCanvasPaintCallback = Box<dyn Fn(CanvasPaintContext<'_>) -> Vec<DisplayItem>>;

enum CanvasPainter {
    Legacy(CanvasPaintCallback),
    Context(ContextCanvasPaintCallback),
    ScrollStable(CanvasPaintCallback),
}

struct RegisteredCanvasPainter {
    callback: CanvasPainter,
    token: Rc<()>,
    refs: usize,
}

struct DeferredCanvasAction {
    node: NodeId,
    painter: u64,
    token: Rc<()>,
    action: Box<dyn FnOnce()>,
}

pub struct CanvasPaintContext<'a> {
    pub bounds: Rect,
    pub clip: Rect,
    node: NodeId,
    painter: u64,
    token: Rc<()>,
    deferred: &'a RefCell<Vec<DeferredCanvasAction>>,
}

impl CanvasPaintContext<'_> {
    pub fn defer(&self, action: impl FnOnce() + 'static) {
        self.deferred.borrow_mut().push(DeferredCanvasAction {
            node: self.node,
            painter: self.painter,
            token: self.token.clone(),
            action: Box::new(action),
        });
    }
}

/// Programmable GPU content binding. `layer` names the external surface:
/// image layers key to the [`ImageId`] slot index; viewport/custom layers
/// use the media owner's namespace (see contract §4).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ViewportContent {
    /// Viewport identity.
    pub viewport: Option<ViewportId>,
    /// External layer key (`None` = nothing to composite yet).
    pub layer: Option<u64>,
}

/// The six retained primitives. Rows/columns/grids are `Box` configurations,
/// not extra kinds.
pub enum NodeKind {
    /// Child composition, background, border, clipping.
    Box(BoxContent),
    /// Displayed text with optional selection/editing.
    Text(Box<TextContent>),
    /// Visual media presentation.
    Media(MediaContent),
    /// Scrollable viewport.
    Scroll(ScrollContent),
    /// Application custom drawing via a registered painter.
    Canvas(CanvasContent),
    /// Programmable GPU content under ordinary UI layout/clipping.
    Viewport3D(ViewportContent),
}

impl NodeKind {
    #[must_use]
    pub fn text(content: TextContent) -> Self {
        Self::Text(Box::new(content))
    }
}

impl fmt::Debug for NodeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NodeKind::Box(b) => f.debug_tuple("Box").field(b).finish(),
            NodeKind::Text(t) => f.debug_tuple("Text").field(t).finish(),
            NodeKind::Media(m) => f.debug_tuple("Media").field(m).finish(),
            NodeKind::Scroll(s) => f.debug_tuple("Scroll").field(s).finish(),
            NodeKind::Canvas(c) => f.debug_tuple("Canvas").field(c).finish(),
            NodeKind::Viewport3D(v) => f.debug_tuple("Viewport3D").field(v).finish(),
        }
    }
}

/// Mount/update descriptor consumed by [`UiTree::mount_spec`],
/// [`UiTree::sync_children`] and [`UiTree::insert_spec`]. Plain data:
///
/// - `kind` + `style` + `children` + `key` describe structure and paint;
/// - dynamic behavior binds separately through stable [`NodeId`]s
///   ([`UiCommand`] queue, [`UiTree::set_action_callback`]).
///
/// The macro-side `Element` type converts into this struct (macro agent owns
/// that conversion); the tree never imports macro-owned types.
#[derive(Debug)]
pub struct NodeSpec {
    pub control: Option<Box<crate::controls::Control>>,
    /// Node properties.
    pub kind: NodeKind,
    /// Typed style.
    pub style: LayoutStyle,
    /// Paint for non-box nodes; boxes retain their legacy `BoxContent::paint`.
    pub paint: Paint,
    /// Stable reconciliation key (`None` = positional).
    pub key: Option<KeyHash>,
    /// Collection window management: when set, the collection runtime driver
    /// owns this container's children and scroll offsets. `update_spec`
    /// applies style/paint only — it never overwrites the live scroll offset
    /// from a stateless spec and never re-syncs children (which would clobber
    /// the realized window with a first-paint guess). Set by collection
    /// lowering for container/header/body nodes; plain nodes leave it false.
    pub collection_managed: bool,
    pub preserve_scroll_offset: bool,
    /// Children in paint order.
    pub children: Vec<NodeSpec>,
}

impl NodeSpec {
    /// Bare descriptor.
    pub fn new(kind: NodeKind, style: LayoutStyle) -> Self {
        Self {
            kind,
            style,
            paint: Paint::default(),
            key: None,
            collection_managed: false,
            preserve_scroll_offset: false,
            control: None,
            children: Vec::new(),
        }
    }

    /// Attach a stable key (fixed-seed hash of any hashable value).
    #[must_use]
    pub fn keyed(mut self, key: impl Hash) -> Self {
        self.key = Some(hash_key(key));
        self
    }

    /// Append a child (paint order).
    #[must_use]
    pub fn child(mut self, c: NodeSpec) -> Self {
        self.children.push(c);
        self
    }
}

/// Action a node can raise (button activation, text commit, ...). Registration
/// lives in the tree; dispatch lives in `events.rs`; handling lives in the
/// host (facade/reactive), which routes back through [`UiCommand`]s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionKind {
    Custom(u64),
    /// Activation gesture (click/tap/Enter on an activatable node).
    Activate,
    AccessibilityActivate,
    /// Editable text content changed (carries the new committed text).
    TextChanged,
    /// Keyboard focus entered or left the node.
    FocusChanged,
    /// Enter in a single-line editable field.
    Submit,
    AccessibilityRequest,
    ShowContextMenu,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AccessibilityRequest {
    SetValue(f64),
    Increment,
    Decrement,
    ShowContextMenu,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ActivationSource {
    Pointer {
        down: aqua_core::PointerEvent,
        up: aqua_core::PointerEvent,
        button: aqua_core::PointerButton,
        modifiers: aqua_core::Modifiers,
        click_count: Option<usize>,
    },
    Keyboard(aqua_core::KeyEvent),
    Touch {
        position: Point,
        tap_count: usize,
        long_press: bool,
    },
}

#[derive(Debug, Clone)]
pub struct ActionEvent {
    pub source: Option<ActivationSource>,
    /// Source node.
    pub node: NodeId,
    /// What happened.
    pub kind: ActionKind,
    /// New committed text for [`ActionKind::TextChanged`].
    pub text: Option<String>,
    /// Focused state for [`ActionKind::FocusChanged`].
    pub focused: Option<bool>,
    pub request: Option<AccessibilityRequest>,
}

/// Action callback: event data in, host notification out (channels/signals).
/// Must not block; must not touch the tree (it has no handle to it).
pub type ActionCallback = Box<dyn Fn(ActionEvent)>;

/// Targeted UI update enqueued by bindings/effects and drained before layout.
/// Commands apply in enqueue order; a command naming a removed node is
/// dropped (never panics, never resurrects).
#[derive(Debug)]
pub enum UiCommand {
    RefreshRegion {
        node: NodeId,
        cause: aqua_reactive::BindingCause,
    },
    Property(crate::program::PropertyUpdate),
    Fills(crate::paint::FillUpdate),
    Interaction(Box<interaction::InteractionCommand>),
    EditText {
        node: NodeId,
        revision: Option<u64>,
        edit: crate::input::TextEdit,
    },
    OpenPopup {
        node: NodeId,
        content: Box<crate::element::Element>,
        options: crate::popup::PopupOptions,
    },
    ArmTooltip {
        node: NodeId,
        tooltip: crate::popup::Tooltip,
        trigger: crate::popup::TooltipTrigger,
    },
    HideTooltip {
        node: NodeId,
        trigger: crate::popup::TooltipTrigger,
    },
    TooltipPortalEnter {
        node: NodeId,
    },
    TooltipPortalLeave {
        node: NodeId,
    },
    ChooseOption {
        node: NodeId,
        index: usize,
    },
    SetControlValue {
        node: NodeId,
        value: f64,
    },
    StepControlValue {
        node: NodeId,
        delta: f64,
    },
    FollowTextCaret {
        node: NodeId,
    },
    SetTextPresentation {
        node: NodeId,
        spans: Vec<StyledSpan>,
        glyphs: Vec<TextInlineGlyph>,
    },
    SetTextInlinePaint {
        node: NodeId,
        paints: Vec<TextInlinePaint>,
    },
    /// Replace text content (editor state preserved).
    SetText {
        /// Target node.
        node: NodeId,
        /// New content.
        text: String,
    },
    /// Replace style (layout-invalidating).
    SetStyle {
        /// Target node.
        node: NodeId,
        /// New style.
        style: LayoutStyle,
    },
    /// Scroll to an offset (clamped to content).
    SetScroll {
        /// Target scroll node.
        node: NodeId,
        /// Desired offset.
        offset: Point,
    },
    /// Move keyboard focus (`None` = blur).
    RequestFocus {
        /// Target node.
        node: Option<NodeId>,
    },
    /// Insert a descriptor subtree under `parent` at `index`. Boxed to
    /// keep queued commands small (descriptors own child subtrees).
    Insert {
        /// Parent node.
        parent: NodeId,
        /// Child position.
        index: usize,
        /// Subtree to mount.
        spec: Box<NodeSpec>,
    },
    /// Remove a node and its subtree.
    Remove {
        /// Target node.
        node: NodeId,
    },
    /// Reorder a child within its parent.
    Move {
        /// Parent node.
        parent: NodeId,
        /// Child to move.
        child: NodeId,
        /// New position.
        index: usize,
    },
}

#[derive(Debug)]
enum QueuedCommand {
    Interaction(Box<interaction::InteractionCommand>),
    Property(crate::program::PropertyUpdate),
    Other(Box<UiCommand>),
}

impl QueuedCommand {
    fn into_command(self) -> UiCommand {
        match self {
            Self::Interaction(command) => UiCommand::Interaction(command),
            Self::Property(update) => UiCommand::Property(update),
            Self::Other(command) => *command,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct CommandSink {
    queue: Rc<RefCell<Vec<QueuedCommand>>>,
    invalidation_counter: Rc<std::cell::Cell<u64>>,
}

impl CommandSink {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn invalidation_counter(&self) -> Rc<std::cell::Cell<u64>> {
        self.invalidation_counter.clone()
    }

    pub fn push(&self, cmd: UiCommand) {
        self.queue.borrow_mut().push(match cmd {
            UiCommand::Interaction(command) => QueuedCommand::Interaction(command),
            UiCommand::Property(update) => QueuedCommand::Property(update),
            other => QueuedCommand::Other(Box::new(other)),
        });
    }

    fn take_batch(&self) -> Vec<QueuedCommand> {
        std::mem::take(&mut *self.queue.borrow_mut())
    }

    #[must_use]
    pub fn take(&self) -> Vec<UiCommand> {
        self.take_batch()
            .into_iter()
            .map(QueuedCommand::into_command)
            .collect()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.queue.borrow().len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.queue.borrow().is_empty()
    }
}

/// Accessibility metadata for one node. Roles are assigned explicitly via
/// [`UiTree::set_semantics`]: the default is `Group`, which is correct for
/// plain containers and WRONG for activatable controls — a button left as
/// `Group` is a contract violation (setting a role alone never implements
/// behavior, but a wrong role actively misinforms assistive tech).
#[derive(Debug, Clone, PartialEq)]
pub struct NodeSemantics {
    /// Accessibility role.
    pub role: Role,
    /// Human-readable label (empty label on a `Text` node falls back to its
    /// content at emission).
    pub label: String,
    /// Visible but non-interactive (skipped by focus traversal, announced).
    pub disabled: bool,
    /// Selected state (lists, tabs).
    pub selected: bool,
    /// Value text (sliders, numeric fields, checkboxes).
    pub value_text: Option<String>,
    /// Total collection size and logical positions for virtualized content
    /// (lists report `set_size`/`position_in_set`; tables report row/column
    /// counts and indices). `None` for non-collection nodes.
    pub collection: Option<Box<CollectionSemantics>>,
    pub numeric_range: Option<aqua_core::NumericRangeSemantics>,
    pub live: Option<aqua_core::LiveRegion>,
    pub busy: bool,
    pub language: Option<String>,
    pub active_descendant: bool,
    pub hidden: bool,
}

impl Default for NodeSemantics {
    fn default() -> Self {
        Self {
            role: Role::Group,
            label: String::new(),
            disabled: false,
            selected: false,
            value_text: None,
            collection: None,
            numeric_range: None,
            live: None,
            busy: false,
            language: None,
            active_descendant: false,
            hidden: false,
        }
    }
}

enum AccessGate {
    Open,
    Scoped {
        scope: NodeId,
        path: std::collections::HashSet<NodeId>,
        layered: std::collections::HashSet<NodeId>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModalOrigin {
    Element,
    Host,
}

#[derive(Debug, Clone, Copy)]
struct ModalScope {
    node: NodeId,
    origin: ModalOrigin,
    restore: Option<NodeId>,
}

/// One retained node.
#[repr(C)]
pub struct NodeRecord {
    pub key: Option<KeyHash>,
    pub paint_rev: u64,
    pub dirty_paint: bool,
    pub dirty_layout: bool,
    pub(crate) plain_bindings: bool,
    pub(crate) keyboard_release_activation: bool,
    pub(crate) hit_test_excluded: bool,
    pub(crate) bounds: Option<Rect>,
    pub focusable: bool,
    pub kind: NodeKind,
    pub(crate) style_identity: Option<Rc<LayoutStyle>>,
    pub control: Option<Box<crate::controls::Control>>,
    pub style: LayoutStyle,
    pub(crate) paint_slot: Option<Box<Paint>>,
    pub children: Vec<NodeId>,
    pub parent: Option<NodeId>,
    pub tab_index: i32,
    pub description: Option<String>,
    pub debug_selector: Option<String>,
    pub(crate) tooltip: Option<crate::popup::Tooltip>,
    pub(crate) opens_menu: bool,
    pub semantics: NodeSemantics,
}

fn default_paint() -> &'static Paint {
    thread_local! {
        static DEFAULT: &'static Paint = Box::leak(Box::default());
    }
    DEFAULT.with(|paint| *paint)
}

#[derive(Clone, Copy)]
enum FillMutation {
    Unchanged,
    Plain,
    Other,
}

impl NodeRecord {
    #[inline]
    fn fill_change(&mut self, fill: Option<Oklch>) -> FillMutation {
        let (changed, plain) = match &mut self.kind {
            NodeKind::Box(content) => {
                let plain = content.plain_paint()
                    && content.paint.srgba().is_none()
                    && content.paint.fill().is_some()
                    && fill.is_some();
                (content.set_fill(fill), plain)
            }
            _ => (set_fill_slot(&mut self.paint_slot, fill), false),
        };
        match (changed, plain) {
            (false, _) => FillMutation::Unchanged,
            (true, true) => FillMutation::Plain,
            (true, false) => FillMutation::Other,
        }
    }

    #[must_use]
    pub fn paint(&self) -> &Paint {
        if let NodeKind::Box(content) = &self.kind {
            return content.paint();
        }
        match &self.paint_slot {
            Some(paint) => paint,
            None => default_paint(),
        }
    }
}

impl fmt::Debug for NodeRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeRecord")
            .field("kind", &self.kind)
            .field("children", &self.children.len())
            .field("parent", &self.parent)
            .field("dirty_layout", &self.dirty_layout)
            .field("dirty_paint", &self.dirty_paint)
            .field("paint_rev", &self.paint_rev)
            .field("focusable", &self.focusable)
            .field("key", &self.key)
            .field("semantics", &self.semantics)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TreeFootprint {
    pub nodes: usize,
    pub arena_slots: usize,
    pub arena_slot_bytes: usize,
    pub taffy_nodes: usize,
    pub layout_slots: usize,
    pub interaction_entries: usize,
    pub canvas_painters: usize,
}

/// Per-leaf Taffy context. Text leaves carry measurable content; every other
/// leaf measures from style/availability.
#[derive(Debug, Clone, Default)]
pub struct LeafCtx {
    /// Text measurement input (`None` for non-text leaves).
    pub text: Option<Box<LeafText>>,
}

/// Text measurement input owned by the UI tree.
#[derive(Debug, Clone)]
pub struct LeafText {
    pub text_style: TextStyle,
    pub spans: Vec<StyledSpan>,
    /// Display text to measure.
    pub text: String,
    /// Font size in logical px.
    pub font_size: f32,
    /// Whether to wrap at the available width.
    pub multiline: bool,
    pub memo: Option<MeasureMemo>,
}

#[derive(Debug, Clone, Copy)]
pub struct MeasureMemo {
    epoch: u64,
    max_width_bits: u32,
    measured: crate::layout::Measured,
}

/// Per-frame dirty statistics. Proves that a local update costs work
/// proportional to its dependency closure, not to total tree size:
/// paint-only updates skip Taffy entirely (`layout_skipped`), and hosts can
/// gate scene re-emission on [`FrameStats::content_version`].
#[derive(Debug, Clone, Default)]
pub struct FrameStats {
    /// Whether Taffy was skipped (viewport and layout version unchanged).
    pub layout_skipped: bool,
    /// Commands drained at the start of the last `compute_layout`.
    pub commands_drained: usize,
    /// Taffy leaf-measure calls during the last `compute_layout`.
    pub nodes_measured: usize,
    /// Rects committed during the last `compute_layout`.
    pub nodes_traversed: usize,
    /// Nodes the last `compute_layout` looked at, dirty scan plus commit.
    pub nodes_visited: usize,
    /// Scene ops produced by the last [`UiTree::emit_scene`].
    pub scene_ops: usize,
    /// [`UiTree::content_version`] at the last emit.
    pub content_version: u64,
}

/// Retained tree plus layout engine. `aqua-ui` never touches GPU or windows:
///
/// - layout runs headless through Taffy;
/// - scene emission produces renderer-neutral [`DisplayItem`]s.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MotionGroups {
    pub opacity: bool,
    pub translate: bool,
}

#[derive(Clone, Copy, Debug)]
struct ScrollSlot {
    view: Rect,
    window: Rect,
    op: u32,
    volatile: bool,
    generation: u64,
}

const SCROLL_OVERSCAN_MIN: f32 = 160.0;
const SCROLL_OVERSCAN_MAX: f32 = 480.0;

fn encoded_clip(
    rect: Rect,
    corners: aqua_core::CornerRadii,
    paint: &Paint,
    scale: Option<f32>,
) -> DisplayItem {
    let widths = paint
        .hsla_border
        .filter(|border| border.color.a > 0.0)
        .map(|border| border.widths)
        .or_else(|| {
            paint
                .border
                .filter(|border| border.color.alpha > 0.0)
                .map(|border| {
                    paint
                        .border_widths
                        .unwrap_or_else(|| aqua_core::Insets::uniform(border.width))
                })
        })
        .map(|widths| match scale {
            Some(scale) => {
                let stroke = |width| aqua_core::geometry::snap_device_stroke(width, scale) / scale;
                aqua_core::Insets {
                    top: stroke(widths.top),
                    right: stroke(widths.right),
                    bottom: stroke(widths.bottom),
                    left: stroke(widths.left),
                }
            }
            None => widths,
        })
        .unwrap_or_else(|| aqua_core::Insets::uniform(0.0));
    let bounds = rect.inset(widths);
    let inner = |radius: f32, a: f32, b: f32| (radius - a.min(b)).max(0.0);
    let corners = aqua_core::CornerRadii {
        top_left: inner(corners.top_left, widths.top, widths.left),
        top_right: inner(corners.top_right, widths.top, widths.right),
        bottom_right: inner(corners.bottom_right, widths.bottom, widths.right),
        bottom_left: inner(corners.bottom_left, widths.bottom, widths.left),
    };
    if corners == aqua_core::CornerRadii::default() {
        DisplayItem::PushContentMask { bounds }
    } else {
        DisplayItem::PushRoundedClip { bounds, corners }
    }
}

fn rect_contains_rect(outer: Rect, inner: Rect) -> bool {
    outer.x <= inner.x
        && outer.y <= inner.y
        && outer.right() >= inner.right()
        && outer.bottom() >= inner.bottom()
}

struct TimelineRun {
    timeline: Rc<aqua_style::timeline::Timeline>,
    rest: Paint,
    started: Option<f64>,
    done: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MotionPresentation {
    pub layers: HashMap<NodeId, Point>,
    pub translations: HashMap<NodeId, Point>,
    pub content_shifts: HashMap<NodeId, Point>,
    pub transparent: HashSet<NodeId>,
}

impl MotionPresentation {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
            && self.translations.is_empty()
            && self.content_shifts.is_empty()
            && self.transparent.is_empty()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct VisualSpace<'a> {
    offset: Point,
    world: Transform2D,
    presentation: Option<&'a MotionPresentation>,
}

impl<'a> VisualSpace<'a> {
    pub(crate) const ROOT: Self = Self {
        offset: Point::ZERO,
        world: Transform2D::IDENTITY,
        presentation: None,
    };

    pub(crate) fn presented(tree: &'a UiTree) -> Self {
        Self {
            presentation: (!tree.motion_presentation.is_empty())
                .then_some(&tree.motion_presentation),
            ..Self::ROOT
        }
    }

    pub(crate) fn enter(
        &mut self,
        id: NodeId,
        record: &NodeRecord,
        bounds: Rect,
    ) -> (Transform2D, bool) {
        if let Some(layer) = self.presentation.and_then(|p| p.layers.get(&id)) {
            self.world = Transform2D::translate(layer.x, layer.y).then(self.world);
        }
        let rect = bounds.translate(self.offset.x, self.offset.y);
        let (transform, clips) = match &record.kind {
            NodeKind::Box(content) => match &content.paint {
                crate::style::PaintValue::Styled(paint) => (paint.transform, paint.clip),
                _ => (None, false),
            },
            NodeKind::Scroll(scroll) => {
                let shift = self
                    .presentation
                    .and_then(|p| p.content_shifts.get(&id))
                    .copied()
                    .unwrap_or(Point::ZERO);
                self.offset.x -= scroll.offset.x - shift.x;
                self.offset.y -= scroll.offset.y - shift.y;
                (record.paint().transform, true)
            }
            _ => (record.paint().transform, false),
        };
        let presented = self.presentation.and_then(|p| p.translations.get(&id));
        let anchored = transform.map(|transform| {
            Transform2D::translate(-rect.x, -rect.y)
                .then(transform)
                .then(Transform2D::translate(rect.x, rect.y))
        });
        let anchored = match (anchored, presented) {
            (anchored, Some(at)) => Some(Transform2D {
                tx: at.x,
                ty: at.y,
                ..anchored.unwrap_or(Transform2D::IDENTITY)
            }),
            (anchored, None) => anchored,
        };
        if let Some(anchored) = anchored {
            self.world = anchored.then(self.world);
        }
        (
            Transform2D::translate(rect.x, rect.y).then(self.world),
            clips,
        )
    }
}

#[derive(Clone, Copy)]
struct PointerHit {
    at: Point,
    revision: u64,
    target: Option<NodeId>,
}

pub struct UiTree {
    last_hit: std::cell::Cell<Option<PointerHit>>,
    motion_presentation: MotionPresentation,
    timelines: HashMap<NodeId, TimelineRun>,
    timeline_clock: f64,
    timelines_reduced: bool,
    text_scale: f32,
    pub(crate) shaping_profile: Option<crate::layout::ProfiledMeasurer>,
    pub(crate) fill_owner: Rc<()>,
    fill_changes: Vec<aqua_core::FillPatch>,
    srgba_changes: aqua_core::SrgbaFillBatch,
    fill_base: u64,
    non_fill_version: u64,
    interaction: interaction::InteractionStore,
    editing: aqua_core::EditingConventions,
    encoded_paint: bool,
    portal_roots: std::collections::HashSet<NodeId>,
    portal_order: Vec<NodeId>,
    follow_caret_queue: Vec<NodeId>,
    exiting: std::collections::HashSet<NodeId>,
    access_hidden: std::collections::HashSet<NodeId>,
    modal_scopes: Vec<ModalScope>,
    link_focus: Option<(NodeId, usize)>,
    motion_groups: HashMap<NodeId, MotionGroups>,
    hoist_guards: Vec<(taffy::NodeId, taffy::NodeId)>,
    motion_declared: bool,
    paint_changes: HashSet<NodeId, aqua_core::hash::FastBuild>,
    paint_coverage: crate::incremental::PaintCoverage,
    own_paint_changes: HashSet<NodeId, aqua_core::hash::FastBuild>,
    update_log: crate::program::UpdateLog,
    regions: crate::region::Regions,
    region_errors: Vec<String>,
    laying_regions: bool,
    region_layouts: HashSet<NodeId>,
    pending_region_layouts: HashSet<NodeId>,
    region_viewport: Option<Size>,
    text_index: crate::incremental::TextIndex,
    layout_boundaries: HashSet<NodeId>,
    pending_boundaries: HashSet<NodeId>,
    full_layout: bool,
    layout_work: crate::incremental::LayoutWork,
    emission_contexts: RefCell<Vec<Option<crate::incremental::CachedEmissionContext>>>,
    pub(crate) control_theme: crate::theme::ControlTheme,
    pub(crate) control_skins: HashMap<NodeId, crate::theme::Skin>,
    pub(crate) control_router: crate::controls::ControlRouter,
    pub(crate) type_ahead: crate::navigation::TypeAhead,
    pub(crate) roving: HashMap<NodeId, NodeId>,
    pub(crate) scroll_gesture: crate::scroll_gesture::ScrollGesture,
    pub(crate) scroll_physics: crate::scroll_gesture::ScrollPhysics,
    pub(crate) overscroll: Vec<(NodeId, Point)>,
    pub(crate) input: crate::input::InputRouter,
    nodes: Arena<NodeRecord>,
    root: Option<NodeId>,
    taffy: TaffyTree<LeafCtx>,
    layout_pixel_scale: Option<f32>,
    layout_styles_dirty: bool,
    key_index: RefCell<Option<HashMap<KeyHash, KeySlot>>>,
    structure_epoch: u64,
    tmap: aqua_core::hash::FastMap<RawId, taffy::NodeId>,
    /// Scroll content extents per scroll node.
    content: HashMap<RawId, Size>,
    /// Currently focused node.
    focused: Option<NodeId>,
    hidden_focus: Option<NodeId>,
    pub(crate) focus_generation: u64,
    pub(crate) pending_keyboard_activation: Option<(NodeId, u64)>,
    /// Pending binding commands, drained before layout. Shared cloneably
    /// with reactive effects via [`UiTree::command_sink`].
    sink: CommandSink,
    /// Registered canvas painters by painter id.
    painters: HashMap<u64, RegisteredCanvasPainter>,
    deferred_canvas_actions: RefCell<Vec<DeferredCanvasAction>>,
    prepaints: HashMap<RawId, PrepaintCallback>,
    observers: HashMap<RawId, ObserveCallback>,
    observer_order: RefCell<Option<(u64, Vec<NodeId>)>>,
    observed_version: std::cell::Cell<Option<u64>>,
    /// Next canvas painter id.
    next_painter: u64,
    /// Action callbacks indexed by owner node.
    actions: HashMap<RawId, Vec<(ActionKind, ActionCallback)>>,
    bound_actions: HashMap<RawId, Vec<ActionKind>>,
    /// Armed press per pointer contact: contact id → activatable node.
    /// Set on primary down, consumed on up/cancel. Cleared when the node is
    /// removed or the window loses focus, so a stale arm can never fire.
    press_captures: HashMap<u64, NodeId>,
    pub(crate) press_sources: HashMap<u64, (aqua_core::PointerEvent, aqua_core::PointerButton)>,
    /// Bumped by every layout-invalidating mutation. `compute_layout` runs
    /// Taffy only when this differs from `committed_layout` or the viewport
    /// changed; genuine ancestor/sibling invalidation propagates through
    /// `mark_layout_dirty`, so a local paint change never re-runs layout.
    layout_version: u64,
    /// Layout version covered by the last committed rect set.
    committed_layout: u64,
    /// Bumped by every paint- or layout-affecting mutation. Hosts gate
    /// scene re-emission on this (no per-frame whole-tree walks).
    content_version: u64,
    semantics_version: u64,
    described_by: HashMap<NodeId, Vec<NodeId>>,
    scroll_patches: u64,
    scroll_state: RefCell<HashMap<RawId, ScrollSlot>>,
    scroll_active: RefCell<Vec<RawId>>,
    emit_generation: std::cell::Cell<u64>,
    /// Viewport covered by the last committed rect set.
    last_viewport: Option<Size>,
    /// Statistics for the last layout + emit (dirty-tracking evidence).
    last_stats: FrameStats,
    visited: std::cell::Cell<usize>,
    layout_visited: std::cell::Cell<usize>,
    laid_ahead: HashSet<RawId>,
}

impl Default for UiTree {
    fn default() -> Self {
        Self::new()
    }
}

impl UiTree {
    pub(crate) fn measure_intrinsic_width(
        spec: NodeSpec,
        measurer: &dyn TextMeasurer,
        scale: Option<f32>,
    ) -> Result<f32, String> {
        let mut tree = Self::new();
        tree.set_layout_pixel_scale(scale);
        let root = tree.mount_spec(spec);
        let dirty = tree.collect_dirty_layout(root);
        tree.sync_layout_styles(&dirty)?;
        let troot = tree.tmap[&root.raw()];
        tree.taffy
            .compute_layout_with_measure(
                troot,
                taffy::geometry::Size {
                    width: AvailableSpace::MaxContent,
                    height: AvailableSpace::MaxContent,
                },
                leaf_measure(measurer, scale, &mut 0),
            )
            .map_err(|error| format!("taffy layout failed: {error:?}"))?;
        let width = tree
            .taffy
            .layout(troot)
            .map_err(|error| format!("taffy layout failed: {error:?}"))?
            .size
            .width;
        Ok(width / scale.unwrap_or(1.0))
    }

    pub(crate) fn layout_pixel_scale(&self) -> Option<f32> {
        self.layout_pixel_scale
    }

    #[must_use]
    pub fn editing_conventions(&self) -> aqua_core::EditingConventions {
        self.editing
    }

    pub fn set_editing_conventions(&mut self, conventions: aqua_core::EditingConventions) {
        self.editing = conventions;
    }

    #[must_use]
    pub fn new() -> Self {
        Self {
            interaction: interaction::InteractionStore::default(),
            editing: aqua_core::EditingConventions::Pc,
            fill_owner: Rc::new(()),
            fill_changes: Vec::new(),
            srgba_changes: aqua_core::SrgbaFillBatch::default(),
            fill_base: 0,
            non_fill_version: 0,
            encoded_paint: false,
            last_hit: std::cell::Cell::default(),
            motion_presentation: MotionPresentation::default(),
            portal_roots: std::collections::HashSet::new(),
            follow_caret_queue: Vec::new(),
            portal_order: Vec::new(),
            exiting: std::collections::HashSet::new(),
            access_hidden: std::collections::HashSet::new(),
            modal_scopes: Vec::new(),
            link_focus: None,
            motion_groups: HashMap::new(),
            hoist_guards: Vec::new(),
            motion_declared: false,
            timelines: HashMap::new(),
            timeline_clock: 0.0,
            timelines_reduced: false,
            text_scale: 1.0,
            shaping_profile: None,
            paint_changes: HashSet::default(),
            paint_coverage: crate::incremental::PaintCoverage::Sparse,
            own_paint_changes: HashSet::default(),
            update_log: crate::program::UpdateLog::default(),
            regions: HashMap::new(),
            region_errors: Vec::new(),
            laying_regions: false,
            region_layouts: HashSet::new(),
            pending_region_layouts: HashSet::new(),
            region_viewport: None,
            text_index: crate::incremental::TextIndex::default(),
            layout_boundaries: HashSet::new(),
            pending_boundaries: HashSet::new(),
            full_layout: true,
            layout_work: crate::incremental::LayoutWork::default(),
            emission_contexts: RefCell::new(Vec::new()),
            control_theme: crate::theme::ControlTheme::default(),
            control_skins: HashMap::default(),
            control_router: crate::controls::ControlRouter::default(),
            type_ahead: crate::navigation::TypeAhead::Idle,
            roving: HashMap::default(),
            scroll_gesture: crate::scroll_gesture::ScrollGesture::Idle,
            scroll_physics: crate::scroll_gesture::ScrollPhysics::default(),
            overscroll: Vec::new(),
            input: crate::input::InputRouter::default(),
            nodes: Arena::new(),
            root: None,
            taffy: TaffyTree::new(),
            layout_pixel_scale: None,
            layout_styles_dirty: false,
            key_index: RefCell::new(None),
            structure_epoch: 0,
            tmap: Default::default(),
            content: HashMap::new(),
            focused: None,
            hidden_focus: None,
            focus_generation: 0,
            pending_keyboard_activation: None,
            sink: CommandSink::new(),
            painters: HashMap::new(),
            deferred_canvas_actions: RefCell::new(Vec::new()),
            prepaints: HashMap::new(),
            observers: HashMap::new(),
            observer_order: RefCell::new(None),
            observed_version: std::cell::Cell::new(None),
            next_painter: 1,
            actions: HashMap::new(),
            bound_actions: HashMap::new(),
            press_captures: HashMap::new(),
            press_sources: HashMap::new(),
            layout_version: 0,
            committed_layout: 0,
            content_version: 0,
            semantics_version: 0,
            described_by: HashMap::new(),
            scroll_patches: 0,
            scroll_state: RefCell::new(HashMap::new()),
            scroll_active: RefCell::new(Vec::new()),
            emit_generation: std::cell::Cell::new(0),
            last_viewport: None,
            last_stats: FrameStats::default(),
            visited: std::cell::Cell::new(0),
            layout_visited: std::cell::Cell::new(0),
            laid_ahead: HashSet::new(),
        }
    }

    pub fn take_follow_caret_nodes(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.follow_caret_queue)
    }

    pub fn requeue_follow_caret(&mut self, node: NodeId) {
        self.follow_caret_queue.push(node);
    }

    pub fn take_visited(&self) -> usize {
        self.visited.replace(0)
    }

    pub fn take_layout_visited(&self) -> usize {
        self.layout_visited.replace(0)
    }

    pub fn set_encoded_paint(&mut self, enabled: bool) {
        if self.encoded_paint != enabled {
            self.encoded_paint = enabled;
            self.content_version += 1;
            self.invalidate_fill_changes();
        }
    }

    pub fn set_layout_pixel_scale(&mut self, scale: Option<f32>) -> bool {
        if scale.is_some_and(|value| !value.is_finite() || value <= 0.0) {
            return false;
        }
        if self.layout_pixel_scale == scale {
            return false;
        }
        self.layout_pixel_scale = scale;
        self.full_layout = true;
        self.layout_styles_dirty = true;
        if scale.is_some() {
            self.taffy.disable_rounding();
        } else {
            self.taffy.enable_rounding();
        }
        for &node in self.tmap.values() {
            let _ = self.taffy.mark_dirty(node);
        }
        self.bump_layout();
        for (_, record) in self.nodes.iter_mut() {
            record.dirty_layout = true;
            record.dirty_paint = true;
            record.paint_rev = self.content_version;
        }
        true
    }

    pub fn invalidate_layout_cache(&mut self) {
        self.full_layout = true;
        for &node in self.tmap.values() {
            let _ = self.taffy.mark_dirty(node);
        }
        for (_, node) in self.nodes.iter_mut() {
            node.bounds = None;
        }
        self.content.clear();
        self.bump_layout();
    }

    /// Layout version: bumped by every layout-invalidating mutation.
    #[must_use]
    pub fn layout_version(&self) -> u64 {
        self.layout_version
    }

    /// Content version: bumped by every paint- or layout-affecting mutation.
    /// Hosts skip scene re-emission while this is unchanged.
    #[must_use]
    pub fn content_version(&self) -> u64 {
        self.content_version
    }

    #[must_use]
    pub fn access_revision(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        (
            self.content_version,
            self.semantics_version,
            self.layout_version,
            self.focus_generation,
            self.focused,
            self.scroll_revision(),
            self.sink.invalidation_counter.get(),
        )
            .hash(&mut hasher);
        hasher.finish()
    }

    pub fn invalidation_epoch(&self) -> u64 {
        self.content_version
            .wrapping_add(self.semantics_version)
            .wrapping_add(self.sink.invalidation_counter.get())
    }

    /// Statistics for the last layout + emit.
    #[must_use]
    pub fn last_stats(&self) -> FrameStats {
        self.last_stats.clone()
    }

    /// Nodes whose `paint_rev` is newer than `since` (changed paint, in no
    /// particular order). A linear arena scan — for host invalidation
    /// listing, not per-op hot paths (the render store elides identical
    /// items per node).
    pub fn changed_paint(&self, since: u64) -> Vec<NodeId> {
        self.nodes
            .iter()
            .filter(|(_, r)| r.paint_rev > since)
            .map(|(id, _)| NodeId::from_raw(id))
            .collect()
    }

    fn bump_layout(&mut self) {
        self.layout_version += 1;
        self.content_version += 1;
        self.non_fill_version = self.content_version;
    }

    fn note_paint_change(&mut self, id: NodeId) {
        if self.paint_coverage == crate::incremental::PaintCoverage::Full {
            return;
        }
        self.own_paint_changes.remove(&id);
        self.paint_changes.insert(id);
        if self.paint_changes.len() > 1
            && self.paint_changes.len().saturating_mul(4) >= self.nodes.len()
        {
            self.paint_coverage = crate::incremental::PaintCoverage::Full;
            self.paint_changes.clear();
            self.own_paint_changes.clear();
        }
    }

    pub(crate) fn touch_paint(&mut self, id: NodeId) {
        self.last_hit.take();
        self.note_paint_change(id);
        if self
            .get(id)
            .is_some_and(|record| matches!(record.kind, NodeKind::Text(_)))
        {
            self.text_index.candidates.insert(id);
        }
        self.trace_work(id, crate::program::WorkStage::PaintInvalidated);
        self.content_version += 1;
        self.non_fill_version = self.content_version;
        let rev = self.content_version;
        if let Some(rec) = self.nodes.get_mut(id.raw()) {
            rec.paint_rev = rev;
            rec.dirty_paint = true;
        }
    }

    pub fn descriptor_version(&self) -> u64 {
        self.non_fill_version
    }

    fn invalidate_fill_changes(&mut self) {
        self.non_fill_version = self.content_version;
        self.fill_changes.clear();
        self.srgba_changes.clear();
    }

    fn touch_fill(&mut self, id: NodeId, fill: Oklch) {
        self.content_version += 1;
        if let Some(record) = self.nodes.get_mut(id.raw()) {
            record.paint_rev = self.content_version;
            record.dirty_paint = true;
        }
        if self.paint_coverage == crate::incremental::PaintCoverage::Sparse
            || self.non_fill_version <= self.fill_base
        {
            self.fill_changes
                .push(aqua_core::FillPatch { node: id, fill });
        }
    }

    pub fn take_pending_fills(&mut self) -> Vec<aqua_core::FillPatch> {
        std::mem::take(&mut self.fill_changes)
    }

    pub fn take_fill_changes(&mut self) -> Option<Vec<aqua_core::FillPatch>> {
        if self.non_fill_version > self.fill_base || !self.srgba_changes.is_empty() {
            return None;
        }
        self.fill_base = self.content_version;
        Some(std::mem::take(&mut self.fill_changes))
    }

    pub fn take_color_changes(
        &mut self,
    ) -> Option<(Vec<aqua_core::FillPatch>, Option<aqua_core::SrgbaFillBatch>)> {
        if self.non_fill_version > self.fill_base {
            return None;
        }
        self.fill_base = self.content_version;
        let srgba = if self.srgba_changes.is_empty() {
            None
        } else {
            let next = self.srgba_changes.sibling();
            Some(std::mem::replace(&mut self.srgba_changes, next))
        };
        Some((std::mem::take(&mut self.fill_changes), srgba))
    }

    pub fn acknowledge_fills(&mut self) {
        self.fill_base = self.content_version;
        self.fill_changes.clear();
        self.srgba_changes.clear();
    }

    pub fn recycle_fill_changes(&mut self, mut changes: Vec<aqua_core::FillPatch>) {
        changes.clear();
        if self.fill_changes.is_empty() && changes.capacity() > self.fill_changes.capacity() {
            self.fill_changes = changes;
        }
    }

    /// Tree root (`None` before mount).
    #[must_use]
    pub fn root(&self) -> Option<NodeId> {
        self.root
    }

    /// Node record (live handles only).
    #[must_use]
    pub fn get(&self, id: NodeId) -> Option<&NodeRecord> {
        self.nodes.get(id.raw())
    }

    pub(crate) fn invalidate_bindings(&mut self, id: NodeId) {
        if let Some(record) = self.nodes.get_mut(id.raw()) {
            record.plain_bindings = false;
        }
    }

    pub(crate) fn stable_plain_refresh(&self) -> bool {
        self.pending_commands() == 0 && self.portal_roots.is_empty() && self.exiting.is_empty()
    }

    /// Exclusive node access; marks paint dirty. Callers that change layout
    /// inputs must additionally call [`UiTree::mark_layout_dirty`].
    /// Text content edits MUST go through [`UiTree::set_text`] or the
    /// `TextContent` editing methods (keeps the Taffy measure context and
    /// editor in sync), not this method.
    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut NodeRecord> {
        if !self.nodes.contains(id.raw()) {
            return None;
        }
        self.touch_paint(id);
        self.text_index.candidates.insert(id);
        let record = self.nodes.get_mut(id.raw())?;
        record.plain_bindings = false;
        Some(record)
    }

    pub(crate) fn reset_binding_metadata(&mut self, id: NodeId) {
        let changed = self.get(id).is_some_and(|record| {
            record.description.is_some()
                || record.debug_selector.is_some()
                || record.hit_test_excluded
                || record.keyboard_release_activation
        });
        if changed {
            self.touch_paint(id);
            if let Some(record) = self.nodes.get_mut(id.raw()) {
                record.description = None;
                record.debug_selector = None;
                record.hit_test_excluded = false;
                record.keyboard_release_activation = false;
            }
        }
        if let Some(record) = self.nodes.get_mut(id.raw()) {
            record.tooltip = None;
            record.opens_menu = false;
        }
    }

    /// Currently focused node.
    #[must_use]
    pub fn focused(&self) -> Option<NodeId> {
        self.focused.filter(|id| self.nodes.contains(id.raw()))
    }

    /// Move keyboard focus (validates liveness + focusability). Fires
    /// [`ActionKind::FocusChanged`] on both ends when the focus changes.
    pub fn cancel_blocked_presses(&mut self, allowed: impl Fn(&Self, NodeId) -> bool) {
        let blocked: Vec<_> = self
            .press_captures
            .iter()
            .filter(|(_, node)| {
                self.get(**node).is_none() || self.is_disabled(**node) || !allowed(self, **node)
            })
            .map(|(contact, _)| *contact)
            .collect();
        for contact in blocked {
            self.press_sources.remove(&contact);
            self.take_press(contact);
        }
    }

    pub fn set_focused(&mut self, id: Option<NodeId>) -> bool {
        if id.is_some_and(|node| {
            self.get(node).is_none_or(|record| !record.focusable)
                || self.is_disabled(node)
                || self.is_access_hidden(node)
        }) {
            return false;
        }
        self.hidden_focus = None;
        let previous = self.focused;
        if previous == id {
            return true;
        }
        self.focused = id;
        if let Some(node) = id
            && let Some(composite) = crate::navigation::roving_composite(self, node)
        {
            self.roving.insert(composite, node);
        }
        self.focus_generation = self.focus_generation.wrapping_add(1);
        self.pending_keyboard_activation = None;
        self.link_focus = None;
        self.queue_interaction_focus(previous, id);
        if let Some(prev) = previous
            && self
                .get(prev)
                .is_some_and(|record| record.tooltip.is_some())
        {
            self.sink.push(UiCommand::HideTooltip {
                node: prev,
                trigger: crate::popup::TooltipTrigger::Focus,
            });
        }
        if let Some(next) = id
            && let Some(tooltip) = self.get(next).and_then(|record| record.tooltip.clone())
        {
            self.sink.push(UiCommand::ArmTooltip {
                node: next,
                tooltip,
                trigger: crate::popup::TooltipTrigger::Focus,
            });
        }
        for (node, focused) in [(previous, false), (id, true)] {
            if let Some(node) = node {
                self.invalidate_region_layout(node);
                if self.get(node).is_some_and(|record| {
                    record.paint().focus_ring != crate::style::FocusRing::None
                }) {
                    self.touch_paint(node);
                }
                self.fire_action(ActionEvent {
                    source: None,
                    node,
                    kind: ActionKind::FocusChanged,
                    text: None,
                    focused: Some(focused),
                    request: None,
                });
            }
        }
        true
    }

    pub(crate) fn bump_semantics_version(&mut self) {
        self.semantics_version = self.semantics_version.wrapping_add(1);
    }

    pub fn set_semantics(&mut self, id: NodeId, semantics: NodeSemantics) -> bool {
        let Some(record) = self.nodes.get_mut(id.raw()) else {
            return false;
        };
        if record.semantics == semantics {
            return false;
        }
        record.semantics = semantics;
        self.bump_semantics_version();
        self.follow_hidden_focus();
        true
    }

    fn follow_hidden_focus(&mut self) {
        if let Some(focused) = self.focused {
            if self.is_access_hidden(focused) {
                self.set_focused(None);
                self.hidden_focus = Some(focused);
            }
            return;
        }
        let Some(node) = self
            .hidden_focus
            .filter(|node| !self.is_access_hidden(*node))
        else {
            return;
        };
        self.hidden_focus = None;
        if !self.set_focused(Some(node)) {
            self.focused = Some(node);
            self.focus_generation = self.focus_generation.wrapping_add(1);
            self.queue_interaction_focus(None, self.focused);
        }
    }

    pub fn add_described_by(&mut self, node: NodeId, target: NodeId) -> bool {
        if !self.nodes.contains(node.raw()) || !self.nodes.contains(target.raw()) {
            return false;
        }
        let targets = self.described_by.entry(node).or_default();
        if targets.contains(&target) {
            return false;
        }
        targets.push(target);
        self.semantics_version = self.semantics_version.wrapping_add(1);
        true
    }

    pub fn remove_described_by(&mut self, node: NodeId, target: NodeId) -> bool {
        let Some(targets) = self.described_by.get_mut(&node) else {
            return false;
        };
        let before = targets.len();
        targets.retain(|existing| *existing != target);
        if targets.len() == before {
            return false;
        }
        if targets.is_empty() {
            self.described_by.remove(&node);
        }
        self.semantics_version = self.semantics_version.wrapping_add(1);
        true
    }

    pub fn set_access_hidden(&mut self, node: NodeId, hidden: bool) {
        let changed = match hidden {
            true => self.access_hidden.insert(node),
            false => self.access_hidden.remove(&node),
        };
        if changed {
            self.content_version += 1;
            self.invalidate_fill_changes();
            self.follow_hidden_focus();
        }
    }

    pub fn set_modal_scope(&mut self, node: NodeId, modal: bool) {
        self.update_modal_scope(node, ModalOrigin::Host, modal);
    }

    pub(crate) fn set_element_modal_scope(&mut self, node: NodeId, modal: bool) {
        self.update_modal_scope(node, ModalOrigin::Element, modal);
    }

    fn update_modal_scope(&mut self, node: NodeId, origin: ModalOrigin, modal: bool) {
        let present = self
            .modal_scopes
            .iter()
            .any(|scope| scope.node == node && scope.origin == origin);
        match (modal, present) {
            (true, false) if self.nodes.contains(node.raw()) => {
                let restore = self
                    .focused
                    .filter(|focused| !self.is_within(*focused, node));
                self.modal_scopes.push(ModalScope {
                    node,
                    origin,
                    restore,
                });
            }
            (false, true) => self
                .modal_scopes
                .retain(|scope| scope.node != node || scope.origin != origin),
            _ => return,
        }
        self.bump_semantics_version();
        self.content_version += 1;
    }

    #[must_use]
    pub fn link_count(&self, node: NodeId) -> usize {
        match self.nodes.get(node.raw()).map(|record| &record.kind) {
            Some(NodeKind::Text(text)) if !text.is_editable() => text.interaction_ranges.len(),
            _ => 0,
        }
    }

    #[must_use]
    pub fn link_focus(&self) -> Option<(NodeId, usize)> {
        self.link_focus
            .filter(|(node, index)| self.focused == Some(*node) && *index < self.link_count(*node))
    }

    pub fn focus_link(&mut self, node: NodeId, index: usize) -> bool {
        if index >= self.link_count(node) || !self.set_focused(Some(node)) {
            return false;
        }
        if self.link_focus != Some((node, index)) {
            self.link_focus = Some((node, index));
            self.focus_generation = self.focus_generation.wrapping_add(1);
            self.touch_paint(node);
        }
        true
    }

    pub fn step_link_focus(&mut self, reverse: bool) -> bool {
        let Some((node, index)) = self.link_focus() else {
            return false;
        };
        let next = match reverse {
            true => index.checked_sub(1),
            false => Some(index + 1).filter(|next| *next < self.link_count(node)),
        };
        next.is_some_and(|next| self.focus_link(node, next))
    }

    pub fn enter_link_focus(&mut self, reverse: bool) {
        let Some(node) = self.focused else {
            return;
        };
        match (self.link_count(node), reverse) {
            (0, _) => {}
            (count, true) => {
                self.focus_link(node, count - 1);
            }
            (_, false) => {
                self.focus_link(node, 0);
            }
        }
    }

    #[must_use]
    pub fn active_modal_scope(&self) -> Option<NodeId> {
        self.modal_scopes
            .iter()
            .rev()
            .map(|scope| scope.node)
            .find(|node| self.nodes.contains(node.raw()) && !self.is_access_hidden(*node))
    }

    fn root_layer(&self, node: NodeId) -> Option<NodeId> {
        let mut current = node;
        loop {
            let parent = self.nodes.get(current.raw())?.parent?;
            if Some(parent) == self.root {
                return Some(current);
            }
            current = parent;
        }
    }

    fn layered_above(&self, scope: NodeId) -> Vec<NodeId> {
        let (Some(root), Some(layer)) = (self.root, self.root_layer(scope)) else {
            return Vec::new();
        };
        let children = self
            .nodes
            .get(root.raw())
            .map_or(&[][..], |record| record.children.as_slice());
        children
            .iter()
            .skip_while(|child| **child != layer)
            .skip(1)
            .copied()
            .collect()
    }

    #[must_use]
    pub fn in_modal_domain(&self, node: NodeId) -> bool {
        let Some(scope) = self.active_modal_scope() else {
            return true;
        };
        self.is_within(node, scope)
            || self
                .layered_above(scope)
                .into_iter()
                .any(|layer| self.is_within(node, layer))
    }

    fn removed_scope_restore(&self, removed: NodeId) -> Option<NodeId> {
        self.modal_scopes
            .iter()
            .rev()
            .filter(|scope| self.is_within(scope.node, removed))
            .find_map(|scope| scope.restore)
            .filter(|restore| {
                self.nodes.contains(restore.raw()) && !self.is_within(*restore, removed)
            })
    }

    fn is_node_access_hidden(&self, node: NodeId) -> bool {
        self.exiting.contains(&node)
            || self.access_hidden.contains(&node)
            || self
                .nodes
                .get(node.raw())
                .is_some_and(|record| record.semantics.hidden)
    }

    #[must_use]
    pub fn is_access_hidden(&self, mut node: NodeId) -> bool {
        loop {
            if self.is_node_access_hidden(node) {
                return true;
            }
            match self.nodes.get(node.raw()).and_then(|record| record.parent) {
                Some(parent) => node = parent,
                None => return false,
            }
        }
    }

    fn access_gate(&self) -> AccessGate {
        let Some(scope) = self.active_modal_scope() else {
            return AccessGate::Open;
        };
        let mut path = std::collections::HashSet::new();
        let mut current = self.nodes.get(scope.raw()).and_then(|record| record.parent);
        while let Some(id) = current {
            path.insert(id);
            current = self.nodes.get(id.raw()).and_then(|record| record.parent);
        }
        AccessGate::Scoped {
            scope,
            path,
            layered: self.layered_above(scope).into_iter().collect(),
        }
    }

    fn access_child_visible(&self, gate: &AccessGate, parent: NodeId, child: NodeId) -> bool {
        if self.is_node_access_hidden(child) {
            return false;
        }
        match gate {
            AccessGate::Open => true,
            AccessGate::Scoped {
                scope,
                path,
                layered,
            } => {
                !path.contains(&parent)
                    || child == *scope
                    || path.contains(&child)
                    || layered.contains(&child)
            }
        }
    }

    fn accessible_nodes(&self, gate: &AccessGate) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = self
            .root
            .filter(|root| !self.is_node_access_hidden(*root))
            .map_or(Vec::new(), |root| vec![root]);
        while let Some(id) = stack.pop() {
            out.push(id);
            if let Some(rec) = self.nodes.get(id.raw()) {
                stack.extend(
                    rec.children
                        .iter()
                        .rev()
                        .copied()
                        .filter(|child| self.access_child_visible(gate, id, *child)),
                );
            }
        }
        self.visited.set(self.visited.get() + out.len());
        out
    }

    pub fn emit_semantics(&self) -> Vec<SemanticNode> {
        let mut out = Vec::new();
        let gate = self.access_gate();
        let visible = self.accessible_nodes(&gate);
        let visible_set: HashSet<NodeId> = visible.iter().copied().collect();
        let modal = self.active_modal_scope();
        let active_descendant = visible.iter().copied().find(|id| {
            self.nodes
                .get(id.raw())
                .is_some_and(|record| record.semantics.active_descendant)
        });
        for id in visible {
            let Some(rec) = self.nodes.get(id.raw()) else {
                continue;
            };
            let mut label = rec.semantics.label.clone();
            let mut value_text = rec.semantics.value_text.clone();
            if label.is_empty() {
                match &rec.kind {
                    NodeKind::Text(text) if text.is_editable() => label = text.placeholder.clone(),
                    NodeKind::Text(text) if !text.password => label = text.text().to_owned(),
                    _ if matches!(
                        rec.semantics.role,
                        Role::Button
                            | Role::Checkbox
                            | Role::Tab
                            | Role::MenuItem
                            | Role::ComboBox
                            | Role::Option
                            | Role::Tooltip
                    ) =>
                    {
                        let mut pending = rec.children.iter().rev().copied().collect::<Vec<_>>();
                        let mut labels = Vec::new();
                        while let Some(child) = pending.pop() {
                            if let Some(child) = self.get(child) {
                                match &child.kind {
                                    NodeKind::Text(text) if !text.password => {
                                        labels.push(text.text())
                                    }
                                    _ => pending.extend(child.children.iter().rev().copied()),
                                }
                            }
                        }
                        label = labels.join(" ");
                    }
                    _ => {}
                }
            }
            if let NodeKind::Text(text) = &rec.kind
                && text.is_editable()
            {
                value_text = Some(if text.password {
                    "•".repeat(text.text().chars().count())
                } else {
                    text.text().to_owned()
                });
            }
            let bounds = self.visual_rect(id);
            let numeric_range = match rec.control.as_deref() {
                Some(crate::controls::Control::Slider(control)) => {
                    Some(aqua_core::NumericRangeSemantics {
                        min: control.range.min,
                        max: control.range.max,
                        step: control.range.step,
                        value: control.value,
                    })
                }
                Some(crate::controls::Control::Resize(control)) => {
                    Some(aqua_core::NumericRangeSemantics {
                        min: control.range.min,
                        max: control.range.max,
                        step: control.range.step,
                        value: control.value,
                    })
                }
                _ => rec.semantics.numeric_range,
            };
            let expanded =
                self.interaction_semantics(id)
                    .expanded
                    .or_else(|| match rec.control.as_deref() {
                        Some(crate::controls::Control::Select(control)) => Some(control.is_open()),
                        _ => None,
                    });
            let level = self
                .interaction_semantics(id)
                .level
                .or_else(|| match rec.semantics.role {
                    Role::Heading(level) => Some(usize::from(level)),
                    _ => None,
                });
            let node_active_descendant = match rec.control.as_deref() {
                Some(crate::controls::Control::SelectPopup(_)) => {
                    rec.children.iter().copied().find(|child| {
                        self.access_child_visible(&gate, id, *child)
                            && self
                                .nodes
                                .get(child.raw())
                                .is_some_and(|record| record.semantics.active_descendant)
                    })
                }
                Some(crate::controls::Control::Select(control)) if control.is_open() => {
                    active_descendant.filter(|active| {
                        self.nodes
                            .get(active.raw())
                            .and_then(|record| record.parent)
                            .and_then(|parent| self.nodes.get(parent.raw()))
                            .is_some_and(|parent| {
                                matches!(
                                    parent.control.as_deref(),
                                    Some(crate::controls::Control::SelectPopup(owner))
                                        if *owner == id
                                )
                            })
                    })
                }
                _ => active_descendant
                    .filter(|_| self.focused == Some(id))
                    .filter(|active| *active != id),
            };
            let role = match (rec.semantics.role, &rec.kind) {
                (Role::TextField, NodeKind::Text(text))
                    if text.is_editable() && text.multiline() =>
                {
                    Role::TextArea
                }
                (role, _) => role,
            };
            out.push(SemanticNode {
                node: id,
                role,
                label,
                description: rec.description.clone(),
                focused: self.focused == Some(id),
                disabled: self.is_disabled(id),
                selected: rec.semantics.selected,
                checked: self.interaction_semantics(id).checked,
                value_text,
                numeric_range,
                expanded,
                level,
                children: rec
                    .children
                    .iter()
                    .copied()
                    .filter(|child| self.access_child_visible(&gate, id, *child))
                    .collect(),
                bounds,
                collection: rec.semantics.collection.as_deref().copied(),
                focusable: rec.focusable && !self.is_disabled(id),
                live: rec.semantics.live,
                busy: rec.semantics.busy,
                modal: modal == Some(id),
                language: rec.semantics.language.clone(),
                scroll: self.scroll_offset(id).map(|offset| {
                    let limit = self.scroll_limit(id);
                    aqua_core::ScrollSemantics {
                        x: f64::from(offset.x),
                        y: f64::from(offset.y),
                        x_max: f64::from(limit.x),
                        y_max: f64::from(limit.y),
                    }
                }),
                active_descendant: node_active_descendant,
                described_by: self
                    .described_by
                    .get(&id)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|target| visible_set.contains(target))
                    .collect(),
                context_menu: self.has_action(id, ActionKind::ShowContextMenu),
            });
        }
        out
    }

    /// Set whether a node can take keyboard focus (component behaviors such
    /// as buttons opt in; plain containers stay unfocused). Unknown nodes
    /// fail closed.
    pub fn set_focusable(&mut self, id: NodeId, focusable: bool) -> bool {
        let Some(rec) = self.nodes.get_mut(id.raw()) else {
            return false;
        };
        rec.focusable = focusable;
        let had_tooltip = rec.tooltip.is_some();
        let fallback = rec.parent;
        if !focusable && self.focused == Some(id) {
            self.focused = fallback;
            self.focus_generation = self.focus_generation.wrapping_add(1);
            self.pending_keyboard_activation = None;
            self.queue_interaction_focus(Some(id), fallback);
            if had_tooltip {
                self.sink.push(UiCommand::HideTooltip {
                    node: id,
                    trigger: crate::popup::TooltipTrigger::Focus,
                });
            }
        }
        true
    }

    /// Register an action callback for `(node, kind)` (replaces any prior).
    /// Returned ids from mount/sync stay stable across keyed updates, so one
    /// registration survives reorder; removal drops callbacks with the node.
    pub fn set_action_callback(
        &mut self,
        node: NodeId,
        kind: ActionKind,
        cb: ActionCallback,
    ) -> bool {
        if !self.nodes.contains(node.raw()) {
            return false;
        }
        if let Some(bound) = self.bound_actions.get_mut(&node.raw()) {
            bound.retain(|existing| *existing != kind);
            if bound.is_empty() {
                self.bound_actions.remove(&node.raw());
            }
        }
        let entries = self.actions.entry(node.raw()).or_default();
        if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| *k == kind) {
            *existing = cb;
        } else {
            entries.push((kind, cb));
        }
        true
    }

    pub(crate) fn set_bound_action_callback(
        &mut self,
        node: NodeId,
        kind: ActionKind,
        callback: ActionCallback,
    ) {
        if self.set_action_callback(node, kind, callback) {
            self.invalidate_bindings(node);
            let bound = self.bound_actions.entry(node.raw()).or_default();
            if !bound.contains(&kind) {
                bound.push(kind);
            }
        }
    }

    pub(crate) fn retain_bound_actions(&mut self, node: NodeId, kinds: &[ActionKind]) {
        let Some(bound) = self.bound_actions.get_mut(&node.raw()) else {
            return;
        };
        let mut stale: Vec<ActionKind> = Vec::new();
        bound.retain(|kind| {
            if kinds.contains(kind) {
                true
            } else {
                stale.push(*kind);
                false
            }
        });
        if bound.is_empty() {
            self.bound_actions.remove(&node.raw());
        }
        if !stale.is_empty()
            && let Some(entries) = self.actions.get_mut(&node.raw())
        {
            entries.retain(|(kind, _)| !stale.contains(kind));
            if entries.is_empty() {
                self.actions.remove(&node.raw());
            }
        }
    }

    /// Fire an action: invoke the registered callback with event data only.
    /// Callbacks run during dispatch and cannot reenter the tree; hosts route
    /// follow-up mutations back through [`UiTree::push_command`].
    pub fn fire_action(&self, event: ActionEvent) {
        if let Some(entries) = self.actions.get(&event.node.raw())
            && let Some((_, cb)) = entries.iter().find(|(kind, _)| *kind == event.kind)
        {
            cb(event);
        }
    }

    /// Whether `(node, kind)` has a registered callback.
    #[must_use]
    pub fn has_action(&self, node: NodeId, kind: ActionKind) -> bool {
        self.actions
            .get(&node.raw())
            .is_some_and(|entries| entries.iter().any(|(k, _)| *k == kind))
    }

    /// Whether the node or any ancestor is disabled. Disabled subtrees block
    /// activation, focus, and text input.
    #[must_use]
    pub fn is_disabled(&self, mut id: NodeId) -> bool {
        loop {
            match self.nodes.get(id.raw()) {
                None => return false,
                Some(rec) => {
                    if rec.semantics.disabled {
                        return true;
                    }
                    match rec.parent {
                        Some(p) => id = p,
                        None => return false,
                    }
                }
            }
        }
    }

    /// Arm a press capture: `contact` will activate `node` if released
    /// inside its bounds. Replaces any previous arm for the contact.
    pub fn arm_press(&mut self, contact: u64, node: NodeId) {
        if let Some(previous) = self.press_captures.insert(contact, node) {
            self.queue_interaction_event(previous, interaction::InteractionEvent::Press(false));
        }
        self.queue_interaction_event(node, interaction::InteractionEvent::Press(true));
    }

    /// Consume and return the armed node for `contact`, if any.
    pub fn take_press(&mut self, contact: u64) -> Option<NodeId> {
        let node = self.press_captures.remove(&contact);
        if let Some(node) = node {
            self.queue_interaction_event(node, interaction::InteractionEvent::Press(false));
        }
        node
    }

    /// Clear all armed presses (window focus loss).
    pub fn clear_presses(&mut self) {
        for node in self.press_captures.values().copied().collect::<Vec<_>>() {
            self.queue_interaction_event(node, interaction::InteractionEvent::Press(false));
        }
        self.press_captures.clear();
        self.press_sources.clear();
        self.pending_keyboard_activation = None;
    }

    #[must_use]
    pub fn rect(&self, id: NodeId) -> Option<Rect> {
        self.get(id)?.bounds
    }

    pub(crate) fn text_viewport(&self, id: NodeId) -> Option<Size> {
        let bounds = self.rect(id)?;
        let node = self.tmap.get(&id.raw())?;
        let padding = self
            .taffy
            .layout(*node)
            .unwrap_or_else(|error| {
                panic!("invariant: missing layout for text node {id:?}: {error}")
            })
            .padding;
        let scale = self.layout_pixel_scale.unwrap_or(1.0);
        Some(Size::new(
            (bounds.w - (padding.left + padding.right) / scale).max(0.0),
            (bounds.h - (padding.top + padding.bottom) / scale).max(0.0),
        ))
    }

    /// Scroll content size from the last layout.
    #[must_use]
    pub fn content_size(&self, id: NodeId) -> Option<Size> {
        self.content.get(&id.raw()).copied()
    }

    #[must_use]
    pub fn padding(&self, id: NodeId) -> Option<aqua_core::Insets> {
        let record = self.get(id)?;
        record.style.padding.fixed().or_else(|| {
            let layout = self
                .taffy
                .layout(*self.tmap.get(&id.raw())?)
                .unwrap_or_else(|error| {
                    panic!("invariant: missing layout for padding on {id:?}: {error}")
                });
            let scale = self.layout_pixel_scale.unwrap_or(1.0);
            Some(aqua_core::Insets {
                left: layout.padding.left / scale,
                right: layout.padding.right / scale,
                top: layout.padding.top / scale,
                bottom: layout.padding.bottom / scale,
            })
        })
    }

    /// Number of live nodes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    #[must_use]
    pub fn has_text(&self) -> bool {
        self.nodes.iter().any(
            |(_, record)| matches!(&record.kind, NodeKind::Text(text) if !text.text().is_empty()),
        )
    }

    #[must_use]
    pub fn footprint(&self) -> TreeFootprint {
        TreeFootprint {
            nodes: self.nodes.len(),
            arena_slots: self.nodes.capacity_slots(),
            arena_slot_bytes: std::mem::size_of::<NodeRecord>(),
            taffy_nodes: self.taffy.total_node_count(),
            layout_slots: self.tmap.capacity() + self.content.capacity(),
            interaction_entries: self.interaction.entry_capacity(),
            canvas_painters: self.painters.len(),
        }
    }

    /// Whether the tree is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    /// Enqueue a binding command; applied at the next layout boundary.
    /// Safe to call during event dispatch: commands queue, they never apply
    /// reentrantly.
    pub fn push_command(&mut self, cmd: UiCommand) {
        self.sink.push(cmd);
    }

    /// Cloneable queue handle for reactive effects and host bindings.
    /// Captured callbacks push [`UiCommand`]s here; the tree drains them via
    /// [`UiTree::drain_commands`] before layout. No tree reference is
    /// captured, so effects cannot reenter the tree during dispatch.
    #[must_use]
    pub fn command_sink(&self) -> CommandSink {
        self.sink.clone()
    }

    /// Pending command count (diagnostics: bindings must not grow this
    /// without bound between frames).
    #[must_use]
    pub fn pending_commands(&self) -> usize {
        self.sink.len()
    }

    pub fn drain_commands(&mut self) -> usize {
        let mut queue = self.sink.take_batch();
        let mut count = 0;
        while !queue.is_empty() {
            count += queue.len();
            for cmd in queue {
                match cmd.into_command() {
                    UiCommand::RefreshRegion { node, cause } => {
                        let _cause = self.update_log.enter(cause);
                        if let Some(mut region) = self.regions.remove(&node) {
                            if let Err(error) = region.update(self) {
                                self.region_errors.push(error);
                            }
                            if self.get(node).is_some() {
                                if region.needs_layout() {
                                    self.region_layouts.insert(node);
                                    self.pending_region_layouts.insert(node);
                                } else {
                                    self.region_layouts.remove(&node);
                                }
                                self.regions.insert(node, region);
                            }
                        }
                    }
                    UiCommand::Property(update) => crate::program::apply(self, update),
                    UiCommand::Fills(update) => update.apply(self),
                    UiCommand::Interaction(command) => self.apply_interaction_command(*command),
                    UiCommand::EditText {
                        node,
                        revision,
                        edit,
                    } => {
                        self.apply_text_edit(node, revision, edit);
                    }
                    UiCommand::OpenPopup {
                        node,
                        content,
                        options,
                    } => self
                        .control_router
                        .request(crate::controls::ControlRequest::OpenPopup {
                            owner: node,
                            content,
                            options,
                        }),
                    UiCommand::ArmTooltip {
                        node,
                        tooltip,
                        trigger,
                    } => self
                        .control_router
                        .request(crate::controls::ControlRequest::ArmTooltip {
                            owner: node,
                            tooltip,
                            trigger,
                        }),
                    UiCommand::HideTooltip { node, trigger } => {
                        self.control_router
                            .request(crate::controls::ControlRequest::HideTooltip {
                                owner: node,
                                trigger,
                            })
                    }
                    UiCommand::TooltipPortalEnter { node } => self.control_router.request(
                        crate::controls::ControlRequest::TooltipPortalEnter { owner: node },
                    ),
                    UiCommand::TooltipPortalLeave { node } => self.control_router.request(
                        crate::controls::ControlRequest::TooltipPortalLeave { owner: node },
                    ),
                    UiCommand::ChooseOption { node, index } => {
                        self.choose_control_option(node, index);
                    }
                    UiCommand::SetControlValue { node, value } => {
                        self.set_control_value(node, value);
                    }
                    UiCommand::StepControlValue { node, delta } => {
                        self.step_control_value(node, delta);
                    }
                    UiCommand::FollowTextCaret { node } => {
                        if let Some(record) = self.get_mut(node)
                            && let NodeKind::Text(text) = &mut record.kind
                            && text.external_text_input
                        {
                            text.follow_text_caret = true;
                            self.follow_caret_queue.push(node);
                        }
                    }
                    UiCommand::SetTextPresentation {
                        node,
                        spans,
                        glyphs,
                    } => {
                        self.edit_text(node, |text| {
                            if text.external_text_input {
                                text.spans = spans;
                                text.inline_glyphs = glyphs;
                            }
                        });
                    }
                    UiCommand::SetTextInlinePaint { node, paints } => {
                        self.edit_text(node, |text| {
                            if text.external_text_input {
                                text.inline_paints = paints;
                            }
                        });
                    }
                    UiCommand::SetText { node, text } => {
                        self.set_text(node, text);
                    }
                    UiCommand::SetStyle { node, style } => {
                        self.set_style(node, style);
                    }
                    UiCommand::SetScroll { node, offset } => {
                        self.scroll_to(node, offset);
                    }
                    UiCommand::RequestFocus { node } => {
                        self.set_focused(node);
                    }
                    UiCommand::Insert {
                        parent,
                        index,
                        spec,
                    } => {
                        self.insert_spec(parent, index, *spec);
                    }
                    UiCommand::Remove { node } => {
                        self.remove(node);
                    }
                    UiCommand::Move {
                        parent,
                        child,
                        index,
                    } => {
                        self.move_child(parent, child, index);
                    }
                }
            }
            queue = self.sink.take_batch();
        }
        count
    }

    /// Mount a descriptor tree as the root, replacing any previous root.
    /// Structural replacement only; per-signal updates use commands and
    /// [`UiTree::sync_children`], never remounts.
    pub fn mount_spec(&mut self, spec: NodeSpec) -> NodeId {
        if let Some(old) = self.root {
            self.remove(old);
        }
        let id = self.build_spec(None, spec);
        self.structure_changed();
        self.root = Some(id);
        self.bump_layout();
        id
    }

    #[must_use]
    pub fn has_motion_specs(&self) -> bool {
        self.motion_declared
    }

    #[must_use]
    pub fn motion_spec(&self, id: NodeId) -> Option<Rc<aqua_style::motion::MotionSpec>> {
        self.get(id).and_then(|rec| match &rec.kind {
            NodeKind::Box(content) => content.paint_ref().motion.clone(),
            _ => rec.paint().motion.clone(),
        })
    }

    pub(crate) fn hit_at(
        &self,
        at: Point,
        find: impl FnOnce() -> Option<NodeId>,
    ) -> Option<NodeId> {
        let revision = self
            .structure_epoch
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .wrapping_add(self.scroll_revision());
        if let Some(hit) = self.last_hit.get()
            && hit.at == at
            && hit.revision == revision
        {
            return hit.target;
        }
        let target = find();
        self.last_hit.set(Some(PointerHit {
            at,
            revision,
            target,
        }));
        target
    }

    pub fn set_hit_test_excluded(&mut self, node: NodeId, excluded: bool) {
        if let Some(record) = self.nodes.get_mut(node.raw())
            && record.hit_test_excluded != excluded
        {
            record.hit_test_excluded = excluded;
            self.last_hit.take();
        }
    }

    pub fn set_motion_groups(&mut self, groups: HashMap<NodeId, MotionGroups>) -> bool {
        match self.motion_groups == groups {
            true => false,
            false => {
                self.motion_groups = groups;
                self.content_version += 1;
                self.invalidate_fill_changes();
                true
            }
        }
    }

    pub fn is_portal(&self, node: NodeId) -> bool {
        self.portal_roots.contains(&node)
    }

    #[must_use]
    pub fn is_exiting(&self, node: NodeId) -> bool {
        self.exiting.contains(&node)
    }

    #[must_use]
    pub fn exiting_nodes(&self) -> Vec<NodeId> {
        let mut nodes: Vec<NodeId> = self.exiting.iter().copied().collect();
        nodes.sort_by_key(|node| node.raw().index);
        nodes
    }

    fn exit_motion_of(&self, node: NodeId) -> Option<aqua_style::motion::MotionRef> {
        self.paint(node)
            .and_then(|paint| paint.motion)
            .and_then(|spec| spec.presence.exit_motion())
    }

    fn begin_exit(&mut self, node: NodeId) -> bool {
        let Some(record) = self.get(node) else {
            return false;
        };
        let (Some(parent), Some(_)) = (record.parent, record.key) else {
            return false;
        };
        let mut style = record.style.clone();
        if self.exit_motion_of(node).is_none() {
            return false;
        }
        let (Some(rect), Some(parent_rect)) = (self.rect(node), self.rect(parent)) else {
            return false;
        };
        if self
            .focused
            .is_some_and(|focused| self.is_within(focused, node))
        {
            self.set_focused(Some(parent));
        }
        style.absolute = Some(crate::style::Absolute {
            left: crate::style::Offset::Px(rect.x - parent_rect.x),
            top: crate::style::Offset::Px(rect.y - parent_rect.y),
            right: crate::style::Offset::Auto,
            bottom: crate::style::Offset::Auto,
        });
        style.width = crate::style::Extent::Length(crate::style::Length::Px(rect.w));
        style.height = crate::style::Extent::Length(crate::style::Length::Px(rect.h));
        style.flex_grow = 0.0;
        style.flex_shrink = 0.0;
        self.set_style(node, style);
        self.set_hit_test_excluded(node, true);
        self.exiting.insert(node);
        true
    }

    pub(crate) fn revive(&mut self, node: NodeId) {
        if self.exiting.remove(&node) {
            self.set_hit_test_excluded(node, false);
        }
    }

    #[must_use]
    pub fn is_within(&self, mut node: NodeId, ancestor: NodeId) -> bool {
        loop {
            if node == ancestor {
                return true;
            }
            match self.get(node).and_then(|record| record.parent) {
                Some(parent) => node = parent,
                None => return false,
            }
        }
    }

    pub fn finish_exit(&mut self, node: NodeId) -> bool {
        self.exiting.contains(&node) && self.remove(node)
    }

    pub fn visual_transform(&self, node: NodeId) -> Option<Transform2D> {
        self.transform_in(node, VisualSpace::ROOT)
    }

    pub fn presented_transform(&self, node: NodeId) -> Option<Transform2D> {
        self.transform_in(node, VisualSpace::presented(self))
    }

    pub(crate) fn presented_transparent(&self, node: NodeId) -> bool {
        self.motion_presentation.transparent.contains(&node)
    }

    pub fn present_motion(&mut self, presentation: MotionPresentation) -> bool {
        if self.motion_presentation == presentation {
            return false;
        }
        self.motion_presentation = presentation;
        self.last_hit.take();
        true
    }

    fn transform_in(&self, node: NodeId, space: VisualSpace<'_>) -> Option<Transform2D> {
        thread_local! {
            static PATH: RefCell<Vec<NodeId>> = const { RefCell::new(Vec::new()) };
        }
        let mut path = PATH.with(|path| std::mem::take(&mut *path.borrow_mut()));
        path.clear();
        let result = self.transform_along(node, &mut path, space);
        path.clear();
        PATH.with(|slot| *slot.borrow_mut() = path);
        result
    }

    fn transform_along(
        &self,
        node: NodeId,
        path: &mut Vec<NodeId>,
        mut space: VisualSpace<'_>,
    ) -> Option<Transform2D> {
        let mut current = Some(node);
        while let Some(id) = current {
            path.push(id);
            if self.is_portal(id) {
                break;
            }
            current = self.get(id)?.parent;
        }
        let mut transform = Transform2D::IDENTITY;
        for &id in path.iter().rev() {
            let record = self.get(id)?;
            (transform, _) = space.enter(id, record, record.bounds?);
        }
        Some(transform)
    }

    pub fn pre_transform_rect(&self, node: NodeId) -> Option<Rect> {
        let mut rect = self.rect(node)?;
        let mut current = node;
        while !self.is_portal(current) {
            let Some(parent) = self.get(current)?.parent else {
                break;
            };
            if let NodeKind::Scroll(scroll) = &self.get(parent)?.kind {
                rect = rect.translate(-scroll.offset.x, -scroll.offset.y);
            }
            current = parent;
        }
        Some(rect)
    }

    pub fn visual_rect(&self, node: NodeId) -> Option<Rect> {
        let rect = self.rect(node)?;
        let transform = self.visual_transform(node)?;
        Some(Rect::from_edges(0.0, 0.0, rect.w, rect.h).transform(transform))
    }

    pub fn portal_roots_in_paint_order(&self) -> &[NodeId] {
        &self.portal_order
    }

    pub fn mark_portal(&mut self, node: NodeId) -> bool {
        if self.get(node).is_none_or(|record| record.parent.is_none())
            || !self.portal_roots.insert(node)
        {
            return false;
        }
        self.portal_order.push(node);
        self.last_hit.take();
        true
    }

    pub(crate) fn content_children(&self, node: NodeId) -> Vec<NodeId> {
        self.get(node)
            .map(|record| {
                record
                    .children
                    .iter()
                    .copied()
                    .filter(|child| {
                        !self.portal_roots.contains(child) && !self.exiting.contains(child)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn retained_children(&self, node: NodeId) -> Vec<NodeId> {
        self.get(node)
            .map(|record| {
                record
                    .children
                    .iter()
                    .copied()
                    .filter(|child| !self.portal_roots.contains(child))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Keyed reconciliation of a parent's children against new descriptors:
    /// nodes with equal keys are reused in place (editing state, focus, and
    /// per-row effect scopes keyed by [`NodeId`] survive), new keys insert,
    /// missing keys remove with disposal, and order follows the descriptors.
    /// Unkeyed (`key == None`) children reconcile positionally. A node whose
    /// kind discriminant changes is replaced, not morphed. Text nodes follow
    /// uncontrolled-editor semantics: a reused editable node keeps its live
    /// model, caret, selection, and undo history (descriptor text is the
    /// mount-time default; explicit changes flow through `SetText`
    /// bindings), while static labels take the descriptor text.
    pub fn sync_children(&mut self, parent: NodeId, children: Vec<NodeSpec>) -> Vec<NodeId> {
        let portals: Vec<_> = self
            .get(parent)
            .map(|record| {
                record
                    .children
                    .iter()
                    .copied()
                    .filter(|child| self.portal_roots.contains(child))
                    .collect()
            })
            .unwrap_or_default();
        let old = self.retained_children(parent);
        // Index old children by key; unkeyed fall back to positional reuse.
        let mut by_key: HashMap<KeyHash, NodeId> = HashMap::with_capacity(old.len());
        let mut unkeyed: Vec<NodeId> = Vec::new();
        for id in &old {
            match self.get(*id).and_then(|r| r.key) {
                Some(k) => {
                    by_key.insert(k, *id);
                }
                None => unkeyed.push(*id),
            }
        }
        // O(1) old-position lookup: the previous code scanned `old` per reuse
        // (`O(n^2)` for large keyed lists such as non-virtualized collections).
        let old_index: HashMap<RawId, usize> = old
            .iter()
            .enumerate()
            .map(|(i, id)| (id.raw(), i))
            .collect();
        let mut reused = vec![false; old.len()];
        let mut out: Vec<Option<NodeId>> = Vec::with_capacity(children.len());
        let mut unkeyed_cursor = 0;
        let mut pending: Vec<NodeSpec> = Vec::new();
        let mut evicted: Vec<NodeId> = Vec::new();
        for spec in children {
            let reuse = match spec.key {
                Some(k) => by_key.remove(&k),
                None => {
                    // Positional: next surviving unkeyed old child.
                    while unkeyed_cursor < unkeyed.len()
                        && !self.nodes.contains(unkeyed[unkeyed_cursor].raw())
                    {
                        unkeyed_cursor += 1;
                    }
                    if unkeyed_cursor < unkeyed.len() {
                        let id = unkeyed[unkeyed_cursor];
                        unkeyed_cursor += 1;
                        Some(id)
                    } else {
                        None
                    }
                }
            };
            match reuse {
                Some(id) if self.kind_matches(id, &spec.kind) => {
                    if let Some(&i) = old_index.get(&id.raw()) {
                        reused[i] = true;
                    }
                    self.revive(id);
                    self.update_spec(id, spec);
                    out.push(Some(id));
                }
                _ => {
                    // Fresh or kind-changed: schedule the stale node for batch
                    // removal before replacements mount so its slot (and any
                    // per-row scope keyed to it) disposes first.
                    if let Some(stale) = reuse {
                        evicted.push(stale);
                        if let Some(&i) = old_index.get(&stale.raw()) {
                            reused[i] = true; // accounted for; do not drop again
                        }
                    }
                    pending.push(spec);
                    out.push(None);
                }
            }
        }
        let mut lingering: Vec<NodeId> = Vec::new();
        for (id, used) in old.iter().zip(reused.iter()) {
            if !used {
                if self.exiting.contains(id) || self.begin_exit(*id) {
                    lingering.push(*id);
                } else {
                    evicted.push(*id);
                }
            }
        }
        self.remove_children_batch(parent, &evicted);
        let mut fresh = pending.into_iter();
        let mut built: Vec<NodeId> = Vec::with_capacity(out.len());
        for slot in out {
            match slot {
                Some(id) => built.push(id),
                None => {
                    let spec = fresh.next().expect("pending spec per placeholder");
                    built.push(self.build_detached(spec));
                }
            }
        }
        let content = built.clone();
        self.seat_children(parent, &old, built, &lingering, portals);
        content
    }

    fn seat_children(
        &mut self,
        parent: NodeId,
        old: &[NodeId],
        mut built: Vec<NodeId>,
        lingering: &[NodeId],
        portals: Vec<NodeId>,
    ) -> bool {
        for node in lingering {
            let before = old.iter().position(|id| id == node).unwrap_or(0);
            let anchor = old[..before]
                .iter()
                .rev()
                .find_map(|id| built.iter().position(|kept| kept == id));
            built.insert(anchor.map_or(0, |at| at + 1), *node);
        }
        built.extend(portals.into_iter().filter(|node| self.get(*node).is_some()));
        if self
            .get(parent)
            .is_some_and(|record| record.children == built)
        {
            return false;
        }
        let seated: HashMap<NodeId, usize> = old
            .iter()
            .enumerate()
            .map(|(index, id)| (*id, index))
            .collect();
        let retained: Vec<usize> = built
            .iter()
            .filter_map(|id| seated.get(id).copied())
            .collect();
        if retained.is_sorted() {
            self.children_changed();
        } else {
            self.structure_changed();
        }
        self.seat_in_taffy(parent, &built);
        for &id in &built {
            if let Some(rec) = self.nodes.get_mut(id.raw()) {
                rec.parent = Some(parent);
            }
            if !seated.contains_key(&id) {
                self.index_mounted(id);
            }
        }
        if let Some(rec) = self.nodes.get_mut(parent.raw()) {
            rec.children = built;
            rec.dirty_layout = true;
        }
        self.mark_layout_dirty(parent);
        true
    }

    fn seat_in_taffy(&mut self, parent: NodeId, children: &[NodeId]) {
        let Some(&container) = self.tmap.get(&parent.raw()) else {
            return;
        };
        let guards = self
            .hoist_guards
            .iter()
            .filter(|(owner, _)| *owner == container)
            .map(|(_, guard)| *guard);
        let seated: Vec<taffy::NodeId> = guards
            .chain(
                children
                    .iter()
                    .filter_map(|id| self.tmap.get(&id.raw()).copied()),
            )
            .collect();
        self.taffy
            .set_children(container, &seated)
            .expect("invariant: taffy knows every mapped container");
    }

    pub(crate) fn arrange_children(
        &mut self,
        parent: NodeId,
        order: Vec<NodeId>,
        leaving: &HashSet<NodeId>,
    ) -> bool {
        let Some(record) = self.get(parent) else {
            return false;
        };
        let (portals, old): (Vec<_>, Vec<_>) = record
            .children
            .iter()
            .copied()
            .partition(|child| self.portal_roots.contains(child));
        let kept: HashSet<NodeId> = order.iter().copied().collect();
        let (mut lingering, mut evicted) = (Vec::new(), Vec::new());
        for id in old.iter().copied().filter(|id| !kept.contains(id)) {
            if self.exiting.contains(&id) || (leaving.contains(&id) && self.begin_exit(id)) {
                lingering.push(id);
            } else {
                evicted.push(id);
            }
        }
        self.remove_children_batch(parent, &evicted);
        self.seat_children(parent, &old, order, &lingering, portals) || !evicted.is_empty()
    }

    pub(crate) fn build_row(&mut self, spec: NodeSpec) -> NodeId {
        self.build_detached(spec)
    }

    pub(crate) fn adopt_child(&mut self, parent: NodeId, child: NodeId) {
        self.structure_changed();
        if let Some(previous) = self.get(child).and_then(|record| record.parent) {
            if let Some(record) = self.nodes.get_mut(previous.raw()) {
                record.children.retain(|id| *id != child);
            }
            self.mark_layout_dirty(previous);
        }
        let mut children = self
            .get(parent)
            .expect("invariant: a node is only adopted by a live parent")
            .children
            .clone();
        children.push(child);
        self.seat_in_taffy(parent, &children);
        if let Some(record) = self.nodes.get_mut(child.raw()) {
            record.parent = Some(parent);
        }
        if let Some(record) = self.nodes.get_mut(parent.raw()) {
            record.children = children;
        }
        self.mark_layout_dirty(parent);
    }

    pub(crate) fn body_frame(&self, body: NodeId) -> Option<BodyFrame> {
        let outer = self.rect(body)?;
        let layout = self.taffy.unrounded_layout(*self.tmap.get(&body.raw())?);
        let scale = self.layout_pixel_scale.unwrap_or(1.0);
        let sides =
            layout.padding.left + layout.padding.right + layout.border.left + layout.border.right;
        Some(BodyFrame {
            outer,
            content_width: ((outer.w * scale - sides).round() / scale).max(0.0),
            lead: (layout.padding.top + layout.border.top) / scale,
        })
    }

    pub(crate) fn laid_out_height(&self, id: NodeId) -> Option<f32> {
        self.rect(id)?;
        let layout = self.taffy.unrounded_layout(*self.tmap.get(&id.raw())?);
        Some(layout.size.height / self.layout_pixel_scale.unwrap_or(1.0))
    }

    pub(crate) fn open_row_stand(&mut self, body: NodeId) -> Result<RowStand, String> {
        let container = *self
            .tmap
            .get(&body.raw())
            .ok_or_else(|| format!("collection body {body:?} has no layout node"))?;
        let size = self.taffy.unrounded_layout(container).size;
        let mut style = self
            .taffy
            .style(container)
            .map_err(|error| format!("collection body {body:?} has no style: {error:?}"))?
            .clone();
        style.position = taffy::style::Position::Relative;
        style.size = taffy::geometry::Size {
            width: taffy::style::Dimension::length(size.width),
            height: taffy::style::Dimension::length(size.height),
        };
        style.min_size = taffy::geometry::Size {
            width: taffy::style::LengthPercentageAuto::auto(),
            height: taffy::style::LengthPercentageAuto::auto(),
        };
        style.max_size = style.min_size;
        style.margin = taffy::geometry::Rect {
            left: taffy::style::LengthPercentageAuto::length(0.0),
            right: taffy::style::LengthPercentageAuto::length(0.0),
            top: taffy::style::LengthPercentageAuto::length(0.0),
            bottom: taffy::style::LengthPercentageAuto::length(0.0),
        };
        let node = self
            .taffy
            .new_leaf_with_context(style, LeafCtx { text: None })
            .map_err(|error| format!("collection body {body:?} has no row stand: {error:?}"))?;
        Ok(RowStand {
            node,
            available: taffy::geometry::Size {
                width: AvailableSpace::Definite(size.width),
                height: AvailableSpace::Definite(size.height),
            },
            unseated: HashSet::new(),
        })
    }

    pub(crate) fn measure_row(
        &mut self,
        stand: &mut RowStand,
        row: NodeId,
        measurer: &dyn TextMeasurer,
    ) -> Result<f32, String> {
        let node = *self
            .tmap
            .get(&row.raw())
            .ok_or_else(|| format!("collection row {row:?} has no layout node"))?;
        let dirty = self.collect_dirty_layout(row);
        self.sync_styles_of(&dirty, self.layout_styles_dirty)?;
        self.laid_ahead.extend(dirty);
        stand
            .unseated
            .extend(self.get(row).and_then(|record| record.parent));
        let failed = |error| format!("collection row {row:?} failed to lay out: {error:?}");
        self.taffy
            .set_children(stand.node, &[node])
            .map_err(failed)?;
        let mut measured = 0;
        let scale = self.layout_pixel_scale;
        self.taffy
            .compute_layout_with_measure(
                stand.node,
                stand.available,
                leaf_measure(measurer, scale, &mut measured),
            )
            .map_err(failed)?;
        self.layout_work.measured += measured;
        Ok(self.taffy.unrounded_layout(node).size.height / scale.unwrap_or(1.0))
    }

    pub(crate) fn close_row_stand(&mut self, stand: RowStand) -> Result<(), String> {
        let failed = |error| format!("collection row stand failed to close: {error:?}");
        self.taffy.set_children(stand.node, &[]).map_err(failed)?;
        self.taffy.remove(stand.node).map_err(failed)?;
        for parent in stand.unseated {
            if let Some(record) = self.get(parent) {
                let children = record.children.clone();
                self.seat_in_taffy(parent, &children);
                self.mark_layout_dirty(parent);
            }
        }
        Ok(())
    }

    /// Whether a live node's kind discriminant matches `kind`.
    pub(crate) fn kind_matches(&self, id: NodeId, kind: &NodeKind) -> bool {
        matches!(
            (self.get(id).map(|r| &r.kind), kind),
            (Some(NodeKind::Box(_)), NodeKind::Box(_))
                | (Some(NodeKind::Text(_)), NodeKind::Text(_))
                | (Some(NodeKind::Media(_)), NodeKind::Media(_))
                | (Some(NodeKind::Scroll(_)), NodeKind::Scroll(_))
                | (Some(NodeKind::Canvas(_)), NodeKind::Canvas(_))
                | (Some(NodeKind::Viewport3D(_)), NodeKind::Viewport3D(_))
        )
    }

    /// Update a reused node's props in place (identity preserved).
    pub(crate) fn update_spec(&mut self, id: NodeId, spec: NodeSpec) {
        // Window-managed collection containers (container/header/body): the
        // driver owns children and scroll offsets. Style/paint still flow
        // through; the stateless spec offset (always zero) must never
        // clobber the live scroll, and the spec's first-paint children must
        // never replace the realized window.
        let managed = spec.collection_managed;
        // Style first (marks layout dirty through the ancestor chain).
        self.set_style(id, spec.style);
        self.set_paint(id, spec.paint);
        match spec.kind {
            NodeKind::Text(t) => {
                let live_editable = self.get(id).is_some_and(
                    |r| matches!(r.kind, NodeKind::Text(ref cur) if cur.is_editable()),
                );
                if live_editable && t.is_editable() {
                    // Keyed uncontrolled editor: preserve the live model,
                    // caret, selection, and undo history. Descriptor text is
                    // the mount-time default, not a controlled value —
                    // explicit changes flow through SetText bindings. Apply
                    // cosmetic props only.
                    if let Some(rec) = self.nodes.get_mut(id.raw()) {
                        if let NodeKind::Text(ref mut cur) = rec.kind {
                            cur.text_style = t.text_style;
                            cur.spans = t.spans;
                            cur.inline_glyphs = t.inline_glyphs;
                            cur.inline_paints = t.inline_paints;
                            cur.text_opacity = t.text_opacity;
                            cur.selection_source = t.selection_source;
                            cur.interaction_ranges = t.interaction_ranges;
                            cur.selection_auto_scroll = t.selection_auto_scroll;
                            cur.text_appearance = t.text_appearance;
                            cur.hsl_text_appearance = t.hsl_text_appearance;
                            cur.external_text_input = t.external_text_input;
                            cur.native_text_model = t.native_text_model;
                            cur.viewport_scroll_max = t.viewport_scroll_max;
                            cur.font_size = t.font_size;
                            cur.color = t.color;
                            cur.selectable = t.selectable;
                            cur.wrap = t.wrap;
                            cur.password = t.password;
                            cur.purpose = t.purpose;
                            cur.placeholder = t.placeholder;
                            cur.overflow = t.overflow;
                            cur.placeholder_color = t.placeholder_color;
                            cur.hsla_placeholder_color = t.hsla_placeholder_color;
                            cur.hsl_placeholder_color = t.hsl_placeholder_color;
                        }
                        rec.dirty_paint = true;
                    }
                    self.sync_text_leaf(id);
                    self.touch_paint(id);
                } else if live_editable != t.is_editable() {
                    // Static<->Editable mode change: swap backing (fresh state).
                    if let Some(rec) = self.nodes.get_mut(id.raw()) {
                        rec.kind = NodeKind::Text(t);
                        rec.dirty_paint = true;
                    }
                    self.sync_text_leaf(id);
                    self.touch_paint(id);
                } else {
                    self.set_text(id, t.text());
                    // A static label can be restyled without changing its
                    // string. Reconciliation must retain typography too.
                    if let Some(rec) = self.nodes.get_mut(id.raw())
                        && let NodeKind::Text(ref mut cur) = rec.kind
                    {
                        cur.text_style = t.text_style;
                        cur.spans = t.spans;
                        cur.inline_glyphs = t.inline_glyphs;
                        cur.inline_paints = t.inline_paints;
                        cur.text_opacity = t.text_opacity;
                        cur.selection_source = t.selection_source;
                        cur.interaction_ranges = t.interaction_ranges;
                        cur.selection_auto_scroll = t.selection_auto_scroll;
                        cur.text_appearance = t.text_appearance;
                        cur.hsl_text_appearance = t.hsl_text_appearance;
                        cur.external_text_input = t.external_text_input;
                        cur.native_text_model = t.native_text_model;
                        cur.viewport_scroll_max = t.viewport_scroll_max;
                        cur.font_size = t.font_size;
                        cur.color = t.color;
                        cur.selectable = t.selectable;
                        cur.wrap = t.wrap;
                        cur.placeholder = t.placeholder;
                        cur.overflow = t.overflow;
                        cur.placeholder_color = t.placeholder_color;
                        cur.hsla_placeholder_color = t.hsla_placeholder_color;
                        cur.hsl_placeholder_color = t.hsl_placeholder_color;
                    }
                    self.sync_text_leaf_if_changed(id);
                    self.touch_paint(id);
                }
            }
            NodeKind::Box(b) => {
                if let Some(rec) = self.nodes.get_mut(id.raw()) {
                    if let NodeKind::Box(ref mut cur) = rec.kind {
                        *cur = b;
                    }
                    rec.dirty_paint = true;
                }
                self.touch_paint(id);
            }
            NodeKind::Media(m) => {
                if let Some(rec) = self.nodes.get_mut(id.raw()) {
                    rec.kind = NodeKind::Media(m);
                    rec.dirty_paint = true;
                }
                self.touch_paint(id);
            }
            NodeKind::Scroll(s) => {
                if !managed
                    && !spec.preserve_scroll_offset
                    && let Some(rec) = self.nodes.get_mut(id.raw())
                    && let NodeKind::Scroll(ref mut cur) = rec.kind
                {
                    cur.offset = s.offset;
                }
                self.touch_paint(id);
            }
            NodeKind::Canvas(c) => {
                let incoming = c.painter;
                let previous = self.nodes.get_mut(id.raw()).and_then(|rec| {
                    let previous = match &rec.kind {
                        NodeKind::Canvas(previous) => previous.painter,
                        _ => None,
                    };
                    rec.kind = NodeKind::Canvas(c);
                    rec.dirty_paint = true;
                    previous
                });
                if previous != incoming {
                    if let Some(next) = incoming {
                        self.retain_painter(next);
                    }
                    if let Some(prev) = previous {
                        self.release_painter(prev);
                    }
                }
                self.touch_paint(id);
            }
            NodeKind::Viewport3D(v) => {
                if let Some(rec) = self.nodes.get_mut(id.raw()) {
                    rec.kind = NodeKind::Viewport3D(v);
                    rec.dirty_paint = true;
                }
                self.touch_paint(id);
            }
        }
        if let Some(rec) = self.nodes.get_mut(id.raw()) {
            if rec.key != spec.key {
                rec.key = spec.key;
                self.key_index.get_mut().take();
            }
            self.structure_epoch += 1;
            let mut next = spec.control;
            if let (Some(next), Some(previous)) = (&mut next, &rec.control) {
                next.preserve(previous);
            }
            rec.control = next;
        }
        if managed {
            // Window-managed: children and scroll stay with the driver.
            return;
        }
        // Recurse into children (keyed at every level).
        self.sync_children(id, spec.children);
    }

    fn build_detached(&mut self, spec: NodeSpec) -> NodeId {
        let control = spec.control;
        let key = spec.key;
        let style = spec.style;
        let paint = spec.paint;
        let kind = spec.kind;
        let children = spec.children;
        self.motion_declared |= paint.motion.is_some()
            || matches!(&kind, NodeKind::Box(content) if content.paint_ref().motion.is_some());
        let focusable = matches!(kind, NodeKind::Text(ref t) if t.is_editable())
            || control.as_deref().is_some_and(|control| {
                matches!(
                    control,
                    crate::controls::Control::Slider(_)
                        | crate::controls::Control::Select(_)
                        | crate::controls::Control::Resize(_)
                )
            });
        let text_scale = self.text_scale;
        let ctx = match kind {
            NodeKind::Text(ref t) => LeafCtx {
                text: Some(Box::new(LeafText {
                    text: t.display_text(),
                    font_size: t.font_size * text_scale,
                    text_style: t.effective_text_style_scaled(text_scale),
                    spans: t.shaping_spans_scaled(text_scale),
                    multiline: t.multiline(),
                    memo: None,
                })),
            },
            _ => LeafCtx { text: None },
        };
        let tnode = self
            .taffy
            .new_leaf_with_context(crate::style::to_taffy(&style), ctx)
            .expect("taffy leaf insertion is infallible");
        let paint_slot = (!matches!(&kind, NodeKind::Box(_)) && paint != Paint::default())
            .then(|| Box::new(paint));
        let initial_painter = match &kind {
            NodeKind::Canvas(c) => c.painter,
            _ => None,
        };
        let id = NodeId::from_raw(self.nodes.insert(NodeRecord {
            bounds: None,
            plain_bindings: false,
            style_identity: None,
            control,
            kind,
            style,
            paint_slot,
            children: Vec::new(),
            parent: None,
            dirty_layout: true,
            dirty_paint: true,
            paint_rev: self.content_version + 1,
            focusable,
            tab_index: 0,
            keyboard_release_activation: false,
            description: None,
            debug_selector: None,
            tooltip: None,
            opens_menu: false,
            hit_test_excluded: false,
            key,
            semantics: NodeSemantics::default(),
        }));
        if let Some(pid) = initial_painter {
            self.retain_painter(pid);
        }
        self.tmap.insert(id.raw(), tnode);
        if self
            .get(id)
            .is_some_and(|record| matches!(record.kind, NodeKind::Text(_)))
        {
            self.text_index.candidates.insert(id);
        }
        for child in children {
            let cid = self.build_detached(child);
            self.link_child(id, cid);
        }
        if let Some(paint) = self.paint(id).filter(|paint| paint.timeline.is_some()) {
            self.set_paint(id, paint);
        }
        id
    }

    /// Build a descriptor subtree, attaching the root under `parent`.
    fn build_spec(&mut self, parent: Option<NodeId>, spec: NodeSpec) -> NodeId {
        let id = self.build_detached(spec);
        if let Some(p) = parent {
            self.attach(p, id);
        }
        id
    }

    fn guard_hoisted_children(&mut self, parent: taffy::NodeId) {
        let guard = self
            .taffy
            .new_leaf_with_context(taffy::Style::default(), LeafCtx { text: None })
            .expect("taffy leaf insertion is infallible");
        if self.taffy.add_child(parent, guard).is_ok() {
            self.hoist_guards.push((parent, guard));
        } else {
            let _ = self.taffy.remove(guard);
        }
    }

    fn release_replaced_hoist_guards(&mut self) {
        for (parent, guard) in std::mem::take(&mut self.hoist_guards) {
            let replaced = self
                .taffy
                .parent(guard)
                .and_then(|parent| self.taffy.children(parent).ok())
                .is_some_and(|kids| kids.len() > 1);
            if replaced {
                let _ = self.taffy.remove(guard);
            } else {
                self.hoist_guards.push((parent, guard));
            }
        }
    }

    fn release_hoist_guards(&mut self) {
        for (_, guard) in std::mem::take(&mut self.hoist_guards) {
            let _ = self.taffy.remove(guard);
        }
    }

    /// Detach a taffy child only when it is actually attached to `parent`.
    /// Taffy's `remove_child` fails on a child/parent link that does not
    /// exist — e.g. a fresh detached node being spliced into an order, or a
    /// node whose taffy parent already changed. Never call `remove_child`
    /// without this guard.
    fn detach_child(&mut self, parent: taffy::NodeId, child: taffy::NodeId) {
        if self.taffy.parent(child) == Some(parent) {
            let _ = self.taffy.remove_child(parent, child);
        }
    }

    /// Insert a descriptor subtree under `parent` at `index`. The fresh
    /// subtree is detached by construction, so reorder never removes a node
    /// that was never attached (see [`UiTree::detach_child`]).
    pub fn insert_spec(&mut self, parent: NodeId, index: usize, spec: NodeSpec) -> Option<NodeId> {
        self.get(parent)?;
        let id = self.build_detached(spec);
        let pt = match self.tmap.get(&parent.raw()) {
            Some(&p) => p,
            None => return Some(id),
        };
        // Splice into retained order and taffy order at the same position.
        let mut kids = self
            .get(parent)
            .map(|r| r.children.clone())
            .unwrap_or_default();
        let at = index.min(kids.len());
        kids.insert(at, id);
        // Detach only attached children; the fresh node has no taffy parent.
        let attached: Vec<taffy::NodeId> = kids
            .iter()
            .filter_map(|k| self.tmap.get(&k.raw()).copied())
            .collect();
        for t in attached {
            self.detach_child(pt, t);
        }
        for k in &kids {
            if let Some(&t) = self.tmap.get(&k.raw()) {
                self.taffy.add_child(pt, t).expect("taffy insert");
            }
        }
        self.structure_changed();
        if let Some(rec) = self.nodes.get_mut(parent.raw()) {
            rec.children = kids;
            rec.dirty_layout = true;
        }
        if let Some(rec) = self.nodes.get_mut(id.raw()) {
            rec.parent = Some(parent);
        }
        self.mark_layout_dirty(parent);
        Some(id)
    }

    /// Reorder `child` within `parent` to `index`.
    pub fn move_child(&mut self, parent: NodeId, child: NodeId, index: usize) -> bool {
        let mut kids = match self.get(parent) {
            Some(r) => r.children.clone(),
            None => return false,
        };
        let Some(pos) = kids.iter().position(|c| *c == child) else {
            return false;
        };
        kids.remove(pos);
        kids.insert(index.min(kids.len()), child);
        if let Some(&pt) = self.tmap.get(&parent.raw()) {
            let attached: Vec<taffy::NodeId> = self
                .get(parent)
                .map(|r| r.children.clone())
                .unwrap_or_default()
                .iter()
                .filter_map(|k| self.tmap.get(&k.raw()).copied())
                .collect();
            for t in attached {
                self.detach_child(pt, t);
            }
            for k in &kids {
                if let Some(&t) = self.tmap.get(&k.raw()) {
                    self.taffy.add_child(pt, t).expect("taffy move");
                }
            }
        }
        self.structure_changed();
        if let Some(rec) = self.nodes.get_mut(parent.raw()) {
            rec.children = kids;
            rec.dirty_layout = true;
        }
        self.mark_layout_dirty(parent);
        true
    }

    /// Insert a node, optionally under `parent` (appends to paint order).
    /// Prefer [`UiTree::mount_spec`]/[`UiTree::sync_children`] for
    /// descriptor-driven use.
    pub fn insert(&mut self, parent: Option<NodeId>, kind: NodeKind, style: LayoutStyle) -> NodeId {
        let id = self.build_detached(NodeSpec {
            kind,
            style,
            paint: Paint::default(),
            key: None,
            collection_managed: false,
            preserve_scroll_offset: false,
            control: None,
            children: Vec::new(),
        });
        if let Some(p) = parent {
            self.attach(p, id);
        } else if self.root.is_none() {
            self.structure_changed();
            self.root = Some(id);
        }
        id
    }

    /// Attach an existing root-less node under `parent`.
    pub fn attach(&mut self, parent: NodeId, child: NodeId) {
        if self.link_child(parent, child) {
            self.structure_changed();
            self.mark_layout_dirty(parent);
        }
    }

    fn link_child(&mut self, parent: NodeId, child: NodeId) -> bool {
        let (pt, ct) = match (self.tmap.get(&parent.raw()), self.tmap.get(&child.raw())) {
            (Some(&p), Some(&c)) => (p, c),
            _ => return false,
        };
        self.taffy.add_child(pt, ct).expect("taffy attach");
        if let Some(rec) = self.nodes.get_mut(parent.raw()) {
            rec.children.push(child);
            rec.dirty_layout = true;
        }
        if let Some(rec) = self.nodes.get_mut(child.raw()) {
            rec.parent = Some(parent);
            rec.dirty_layout = true;
        }
        true
    }

    fn retain_painter(&mut self, pid: u64) {
        if let Some(entry) = self.painters.get_mut(&pid) {
            entry.refs += 1;
        }
    }

    fn release_painter(&mut self, pid: u64) {
        if let Some(entry) = self.painters.get_mut(&pid) {
            entry.refs = entry.refs.saturating_sub(1);
            if entry.refs == 0 {
                self.painters.remove(&pid);
            }
        }
    }

    fn teardown_node(
        &mut self,
        n: NodeId,
        focus_fallback: Option<NodeId>,
        stack: &mut Vec<NodeId>,
    ) {
        if self.focused == Some(n) {
            self.focused = focus_fallback;
        }
        if self.hidden_focus == Some(n) {
            self.hidden_focus = focus_fallback;
        }
        if !self.modal_scopes.is_empty() {
            self.modal_scopes.retain(|scope| scope.node != n);
        }
        if let Some(rec) = self.nodes.get(n.raw()) {
            stack.extend(rec.children.iter().copied());
        }
        if let Some(t) = self.tmap.remove(&n.raw()) {
            let _ = self.taffy.remove(t);
        }
        if !self.portal_roots.is_empty() {
            self.portal_roots.remove(&n);
        }
        if !self.exiting.is_empty() {
            self.exiting.remove(&n);
        }
        if !self.access_hidden.is_empty() {
            self.access_hidden.remove(&n);
        }
        if !self.portal_order.is_empty() {
            self.portal_order.retain(|node| *node != n);
        }
        self.described_by.remove(&n);
        self.described_by.retain(|_, targets| {
            targets.retain(|target| *target != n);
            !targets.is_empty()
        });
        self.remove_interaction(n);
        self.control_router.remove_node(n);
        self.control_skins.remove(&n);
        self.roving.remove(&n);
        self.cancel_input_node(n);
        self.text_index.candidates.remove(&n);
        if self.text_index.viewport.remove(&n) {
            self.text_index.revision = self.text_index.revision.wrapping_add(1);
        }
        if self.text_index.selection.remove(&n) {
            self.text_index.selection_changes.insert(n);
        }
        if !self.region_layouts.is_empty() {
            self.region_layouts.remove(&n);
        }
        if !self.pending_region_layouts.is_empty() {
            self.pending_region_layouts.remove(&n);
        }
        self.update_log.forget(n);
        if !self.layout_boundaries.is_empty() {
            self.layout_boundaries.remove(&n);
        }
        if !self.pending_boundaries.is_empty() {
            self.pending_boundaries.remove(&n);
        }
        if !self.regions.is_empty() {
            self.regions.remove(&n);
        }
        if !self.paint_changes.is_empty() {
            self.paint_changes.remove(&n);
        }
        if !self.own_paint_changes.is_empty() {
            self.own_paint_changes.remove(&n);
        }
        if let Some(slot) = self
            .emission_contexts
            .borrow_mut()
            .get_mut(n.raw().index as usize)
        {
            *slot = None;
        }
        self.content.remove(&n.raw());
        self.actions.remove(&n.raw());
        self.prepaints.remove(&n.raw());
        self.observers.remove(&n.raw());
        self.bound_actions.remove(&n.raw());
        if let Ok(rec) = self.nodes.remove(n.raw())
            && let NodeKind::Canvas(canvas) = rec.kind
            && let Some(pid) = canvas.painter
        {
            self.release_painter(pid);
        }
    }

    pub(crate) fn remove_children_batch(&mut self, parent: NodeId, children: &[NodeId]) -> usize {
        if children.is_empty() || !self.nodes.contains(parent.raw()) {
            return 0;
        }
        let mut evicted_set: HashSet<RawId> = HashSet::with_capacity(children.len());
        let mut roots: Vec<(NodeId, Option<NodeId>)> = Vec::with_capacity(children.len());
        let mut any_out_of_flow = false;
        let has_modal_scopes = !self.modal_scopes.is_empty();
        for &child in children {
            let Some(rec) = self.nodes.get(child.raw()) else {
                continue;
            };
            if rec.parent != Some(parent) || !evicted_set.insert(child.raw()) {
                continue;
            }
            any_out_of_flow |= rec.style.absolute.is_some();
            let fallback = if has_modal_scopes {
                self.removed_scope_restore(child).or(Some(parent))
            } else {
                Some(parent)
            };
            roots.push((child, fallback));
        }
        if roots.is_empty() {
            return 0;
        }
        let previous_focus = self.focused;
        if let Some(&pt) = self.tmap.get(&parent.raw()) {
            let evicted_taffy: HashSet<taffy::NodeId> = roots
                .iter()
                .filter_map(|(child, _)| self.tmap.get(&child.raw()).copied())
                .collect();
            if !evicted_taffy.is_empty()
                && let Ok(current) = self.taffy.children(pt)
            {
                let remaining: Vec<taffy::NodeId> = current
                    .into_iter()
                    .filter(|ct| !evicted_taffy.contains(ct))
                    .collect();
                let _ = self.taffy.set_children(pt, &remaining);
                if any_out_of_flow && remaining.is_empty() {
                    self.guard_hoisted_children(pt);
                }
            }
        }
        self.children_changed();
        for (child, _) in &roots {
            self.unindex_unmounted(*child);
        }
        if let Some(prec) = self.nodes.get_mut(parent.raw()) {
            prec.children.retain(|c| !evicted_set.contains(&c.raw()));
        }
        self.mark_layout_dirty(parent);

        let mut stack = Vec::with_capacity(roots.len());
        for (root_child, focus_fallback) in &roots {
            stack.push(*root_child);
            while let Some(n) = stack.pop() {
                self.teardown_node(n, *focus_fallback, &mut stack);
            }
        }
        if let Some(focused) = self.focused
            && !self.nodes.contains(focused.raw())
        {
            self.focused = Some(parent);
        }
        if self
            .hidden_focus
            .is_some_and(|node| !self.nodes.contains(node.raw()))
        {
            self.hidden_focus = Some(parent);
        }
        if !self.press_captures.is_empty() {
            self.press_captures
                .retain(|_, n| self.nodes.contains(n.raw()));
        }
        if previous_focus != self.focused {
            self.focus_generation = self.focus_generation.wrapping_add(1);
            self.pending_keyboard_activation = None;
            self.link_focus = None;
        }
        self.queue_interaction_focus(previous_focus, self.focused);
        roots.len()
    }

    pub fn remove(&mut self, id: NodeId) -> bool {
        let Some(rec) = self.nodes.get(id.raw()) else {
            return false;
        };
        let out_of_flow = rec.style.absolute.is_some();
        let focus_fallback = self.removed_scope_restore(id).or(rec.parent);
        let previous_focus = self.focused;
        if self.focused == Some(id) {
            self.focused = focus_fallback;
        }
        if let Some(p) = rec.parent {
            if let (Some(&pt), Some(&ct)) = (self.tmap.get(&p.raw()), self.tmap.get(&id.raw())) {
                self.detach_child(pt, ct);
                if out_of_flow && self.taffy.children(pt).is_ok_and(|kids| kids.is_empty()) {
                    self.guard_hoisted_children(pt);
                }
            }
            self.structure_changed();
            if let Some(prec) = self.nodes.get_mut(p.raw()) {
                prec.children.retain(|c| *c != id);
            }

            self.mark_layout_dirty(p);
        } else if self.root == Some(id) {
            self.structure_changed();
            self.root = None;
            self.bump_layout();
        }

        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            self.teardown_node(n, focus_fallback, &mut stack);
        }

        if !self.press_captures.is_empty() {
            self.press_captures
                .retain(|_, n| self.nodes.contains(n.raw()));
        }
        if previous_focus != self.focused {
            self.focus_generation = self.focus_generation.wrapping_add(1);
            self.pending_keyboard_activation = None;
            self.link_focus = None;
        }
        self.queue_interaction_focus(previous_focus, self.focused);
        true
    }

    /// Effective paint for any node. Boxes preserve the legacy paint storage.
    #[must_use]
    pub fn paint(&self, id: NodeId) -> Option<Paint> {
        self.get(id).map(|rec| match &rec.kind {
            NodeKind::Box(b) => b.paint_ref().into_owned(),
            _ => rec.paint().clone(),
        })
    }

    pub fn set_paint(&mut self, id: NodeId, paint: Paint) -> bool {
        let Some(timeline) = paint.timeline.clone() else {
            self.timelines.remove(&id);
            return self.write_paint(id, paint);
        };
        match self.timelines.get_mut(&id) {
            Some(run) if run.timeline == timeline => {
                if run.rest == paint {
                    return false;
                }
                run.rest = paint;
            }
            _ => {
                self.timelines.insert(
                    id,
                    TimelineRun {
                        timeline,
                        rest: paint,
                        started: None,
                        done: false,
                    },
                );
            }
        }
        let shown = self.timeline_paint(id);
        shown.is_some_and(|shown| self.write_paint(id, shown))
    }

    fn timeline_paint(&self, id: NodeId) -> Option<Paint> {
        let run = self.timelines.get(&id)?;
        let elapsed = match (run.done || self.timelines_reduced, run.started) {
            (true, _) => run.timeline.duration(),
            (false, Some(started)) => (self.timeline_clock - started) as f32,
            (false, None) => run.timeline.offset(),
        };
        let size = self.rect(id).map_or((0.0, 0.0), |rect| (rect.w, rect.h));
        Some(run.timeline.sample(&run.rest, size, elapsed))
    }

    pub fn advance_timelines(&mut self, now: f64, reduced: bool) -> bool {
        self.timeline_clock = now;
        self.timelines_reduced = reduced;
        let nodes = &self.nodes;
        self.timelines.retain(|id, _| nodes.get(id.raw()).is_some());
        let running: Vec<NodeId> = self
            .timelines
            .iter()
            .filter(|(_, run)| !run.done)
            .map(|(id, _)| *id)
            .collect();
        let mut animating = false;
        for id in running {
            let Some(run) = self.timelines.get_mut(&id) else {
                continue;
            };
            let offset = f64::from(run.timeline.offset());
            let started = *run.started.get_or_insert(now - offset);
            run.done = reduced || run.timeline.finished((now - started) as f32);
            animating |= !run.done;
            if let Some(shown) = self.timeline_paint(id) {
                self.write_paint(id, shown);
            }
        }
        animating
    }

    #[must_use]
    pub fn timelines_running(&self) -> bool {
        self.timelines.values().any(|run| !run.done)
    }

    fn write_paint(&mut self, id: NodeId, paint: Paint) -> bool {
        self.motion_declared |= paint.motion.is_some();
        let Some(rec) = self.nodes.get_mut(id.raw()) else {
            return false;
        };
        let current = match &rec.kind {
            NodeKind::Box(b) => b.paint_ref(),
            _ => std::borrow::Cow::Borrowed(rec.paint()),
        };
        if *current == paint {
            return false;
        }
        let own_only = self.paint_coverage == crate::incremental::PaintCoverage::Sparse && {
            let mut normalized = current.as_ref().clone();
            normalized.opacity = paint.opacity;
            normalized.fill = paint.fill;
            current.opacity.is_some() == paint.opacity.is_some()
                && current.fill.is_some() == paint.fill.is_some()
                && normalized == paint
        };
        let border = |paint: &Paint| {
            paint.hsla_border.map(|border| border.widths).or_else(|| {
                paint.border.map(|border| {
                    paint
                        .border_widths
                        .unwrap_or_else(|| aqua_core::Insets::uniform(border.width))
                })
            })
        };
        let layout_changed =
            self.layout_pixel_scale.is_some() && border(&current) != border(&paint);
        match &mut rec.kind {
            NodeKind::Box(b) => b.set_paint(paint),
            _ => {
                rec.paint_slot = (paint != Paint::default()).then(|| Box::new(paint));
            }
        }
        if layout_changed {
            self.mark_layout_dirty(id);
        }
        self.invalidate_paint(id, own_only);
        true
    }

    fn invalidate_paint(&mut self, id: NodeId, own_only: bool) {
        let local = own_only
            && self.paint_coverage == crate::incremental::PaintCoverage::Sparse
            && (!self.paint_changes.contains(&id) || self.own_paint_changes.contains(&id));
        self.touch_paint(id);
        if local && self.paint_coverage == crate::incremental::PaintCoverage::Sparse {
            self.own_paint_changes.insert(id);
        }
    }

    pub fn set_fill(&mut self, id: NodeId, fill: Option<Oklch>) -> bool {
        let Some(record) = self.nodes.get_mut(id.raw()) else {
            return false;
        };
        let change = record.fill_change(fill);
        if matches!(change, FillMutation::Unchanged) {
            return false;
        }
        self.content_version += 1;
        record.paint_rev = self.content_version;
        record.dirty_paint = true;
        match (change, fill) {
            (FillMutation::Plain, Some(fill)) if self.non_fill_version <= self.fill_base => {
                self.fill_changes
                    .push(aqua_core::FillPatch { node: id, fill });
            }
            (FillMutation::Plain, _) => {}
            _ => self.invalidate_fill_changes(),
        }
        true
    }

    pub(crate) fn set_fills(&mut self, nodes: &[NodeId], colors: &[Oklch]) {
        let revision = self.content_version + 1;
        let mut changed = false;
        let mut other = false;
        for (&id, &fill) in nodes.iter().zip(colors) {
            let Some(record) = self.nodes.get_mut(id.raw()) else {
                continue;
            };
            let change = record.fill_change(Some(fill));
            if matches!(change, FillMutation::Unchanged) {
                continue;
            }
            changed = true;
            record.paint_rev = revision;
            record.dirty_paint = true;
            match change {
                FillMutation::Plain if self.non_fill_version <= self.fill_base => {
                    self.fill_changes
                        .push(aqua_core::FillPatch { node: id, fill });
                }
                FillMutation::Plain => {}
                _ => other = true,
            }
        }
        if changed {
            self.content_version = revision;
            if other {
                self.invalidate_fill_changes();
            }
        }
    }

    pub(crate) fn set_srgba_fills(&mut self, nodes: &[NodeId], colors: &[aqua_core::Srgba8]) {
        let revision = self.content_version + 1;
        let mut changed = false;
        let mut other = false;
        for (&id, &fill) in nodes.iter().zip(colors) {
            let Some(record) = self.nodes.get_mut(id.raw()) else {
                continue;
            };
            let (different, plain) = match &mut record.kind {
                NodeKind::Box(content) => {
                    let plain = content.srgba().is_some();
                    (content.set_srgba(fill), plain)
                }
                _ => (
                    set_fill_slot(&mut record.paint_slot, Some(fill.to_oklch())),
                    false,
                ),
            };
            if !different {
                continue;
            }
            changed = true;
            record.paint_rev = revision;
            record.dirty_paint = true;
            if plain {
                if self.non_fill_version <= self.fill_base {
                    self.srgba_changes
                        .push(aqua_core::SrgbaFillPatch { node: id, fill });
                }
            } else {
                other = true;
            }
        }
        if changed {
            self.content_version = revision;
            if other {
                self.invalidate_fill_changes();
            }
        }
    }

    pub(crate) fn refresh_plain_box(
        &mut self,
        id: NodeId,
        fill: Option<Oklch>,
        style: &Rc<LayoutStyle>,
    ) {
        let Some(record) = self.nodes.get_mut(id.raw()) else {
            return;
        };
        if !record
            .style_identity
            .as_ref()
            .is_some_and(|current| Rc::ptr_eq(current, style))
        {
            record.style_identity = Some(Rc::clone(style));
        }
        let (changed, had_fill) = match &mut record.kind {
            NodeKind::Box(content) => {
                let had_fill = content.paint.fill().is_some();
                (content.set_fill(fill), had_fill)
            }
            _ => (false, false),
        };
        if changed {
            match (had_fill, fill) {
                (true, Some(fill)) => self.touch_fill(id, fill),
                _ => self.touch_paint(id),
            }
        }
    }

    /// Register (or replace) the painter for a canvas node. Returns the
    /// painter id. The callback runs at emission with the committed bounds.
    pub fn set_canvas_painter(&mut self, id: NodeId, paint: CanvasPaintCallback) -> Option<u64> {
        self.set_registered_canvas_painter(id, CanvasPainter::Legacy(paint))
    }

    pub fn set_scroll_stable_canvas_painter(
        &mut self,
        id: NodeId,
        paint: CanvasPaintCallback,
    ) -> Option<u64> {
        self.set_registered_canvas_painter(id, CanvasPainter::ScrollStable(paint))
    }

    pub fn set_context_canvas_painter(
        &mut self,
        id: NodeId,
        paint: ContextCanvasPaintCallback,
    ) -> Option<u64> {
        self.set_registered_canvas_painter(id, CanvasPainter::Context(paint))
    }

    fn set_registered_canvas_painter(&mut self, id: NodeId, paint: CanvasPainter) -> Option<u64> {
        let rec = self.nodes.get(id.raw())?;
        let NodeKind::Canvas(c) = rec.kind else {
            return None;
        };
        let pid = c.painter.unwrap_or_else(|| {
            let p = self.next_painter;
            self.next_painter += 1;
            p
        });
        let refs = c
            .painter
            .and_then(|existing| self.painters.get(&existing).map(|entry| entry.refs))
            .unwrap_or(1);
        self.painters.insert(
            pid,
            RegisteredCanvasPainter {
                callback: paint,
                token: Rc::new(()),
                refs,
            },
        );
        if let Some(rec) = self.nodes.get_mut(id.raw()) {
            rec.plain_bindings = false;
            if let NodeKind::Canvas(ref mut c) = rec.kind {
                c.painter = Some(pid);
            }
            rec.dirty_paint = true;
        }
        self.touch_paint(id);
        Some(pid)
    }

    pub(crate) fn clear_canvas_painter(&mut self, id: NodeId) {
        let painter = match self.nodes.get_mut(id.raw()) {
            Some(record) => match &mut record.kind {
                NodeKind::Canvas(canvas) => canvas.painter.take(),
                _ => None,
            },
            None => None,
        };
        if let Some(painter) = painter {
            self.release_painter(painter);
            self.touch_paint(id);
        }
    }

    pub fn set_canvas_prepaint(&mut self, id: NodeId, callback: PrepaintCallback) -> bool {
        if !self
            .get(id)
            .is_some_and(|node| matches!(node.kind, NodeKind::Canvas(_)))
        {
            return false;
        }
        self.prepaints.insert(id.raw(), callback);
        self.invalidate_bindings(id);
        self.touch_paint(id);
        true
    }

    pub fn clear_canvas_prepaint(&mut self, id: NodeId) {
        self.prepaints.remove(&id.raw());
    }

    pub fn set_canvas_observer(&mut self, id: NodeId, callback: ObserveCallback) -> bool {
        if !self
            .get(id)
            .is_some_and(|node| matches!(node.kind, NodeKind::Canvas(_)))
        {
            return false;
        }
        self.observers.insert(id.raw(), callback);
        self.invalidate_bindings(id);
        self.observer_order.get_mut().take();
        self.observed_version.set(None);
        true
    }

    pub fn clear_canvas_observer(&mut self, id: NodeId) {
        if self.observers.remove(&id.raw()).is_some() {
            self.observer_order.get_mut().take();
        }
    }

    pub fn run_observers(&self) {
        if self.observers.is_empty() || self.observed_version.get() == Some(self.content_version) {
            return;
        }
        self.observed_version.set(Some(self.content_version));
        let stale = self
            .observer_order
            .borrow()
            .as_ref()
            .is_none_or(|(epoch, _)| *epoch != self.structure_epoch);
        if stale {
            let ordered: Vec<NodeId> = self
                .traverse()
                .into_iter()
                .filter(|node| self.observers.contains_key(&node.raw()))
                .collect();
            *self.observer_order.borrow_mut() = Some((self.structure_epoch, ordered));
        }
        let ordered = self
            .observer_order
            .borrow()
            .as_ref()
            .map(|(_, nodes)| nodes.clone())
            .unwrap_or_default();
        for node in ordered {
            if let Some(callback) = self.observers.get(&node.raw()) {
                callback(self, node);
            }
        }
    }

    pub fn observe_clip(&self, node: NodeId) -> Rect {
        let viewport =
            Rect::from_origin_size(Point::ZERO, self.last_viewport.unwrap_or(Size::ZERO));
        let mut clip = viewport;
        let mut cursor = Some(node);
        while let Some(id) = cursor {
            let Some(record) = self.get(id) else {
                break;
            };
            let clips = matches!(&record.kind, NodeKind::Box(b) if b.paint_ref().clip)
                || matches!(record.kind, NodeKind::Scroll(_))
                || (!matches!(&record.kind, NodeKind::Box(_)) && record.paint().clip);
            if clips && let Some(rect) = self.visual_rect(id) {
                clip = clip.intersect(rect);
            }
            if self.is_portal(id) {
                break;
            }
            cursor = record.parent;
        }
        clip
    }

    pub fn mark_layout_dirty(&mut self, mut id: NodeId) {
        let changed = id;
        self.note_paint_change(id);
        self.bump_layout();
        loop {
            if self.region_layouts.contains(&id) {
                self.pending_region_layouts.insert(id);
            }
            self.trace_work(id, crate::program::WorkStage::LayoutInvalidated);
            let Some(rec) = self.nodes.get_mut(id.raw()) else {
                return;
            };
            rec.dirty_layout = true;
            if let Some(&node) = self.tmap.get(&id.raw()) {
                let _ = self.taffy.mark_dirty(node);
            }
            let fixed = |extent| matches!(extent, crate::style::Extent::Length(crate::style::Length::Px(px)) if px.is_finite() && px >= 0.0);
            let contained = id != changed
                && rec.style.absolute.is_some()
                && fixed(rec.style.width)
                && fixed(rec.style.height)
                && matches!(rec.kind, NodeKind::Box(_))
                && rec.parent.is_some()
                && self.layout_pixel_scale.is_none()
                && self.hoist_guards.is_empty();
            if rec.bounds.is_some() && (contained || self.layout_boundaries.contains(&id)) {
                self.pending_boundaries.insert(id);
                if contained && !self.region_layouts.is_empty() {
                    self.invalidate_region_layout(id);
                }
                return;
            }
            match rec.parent {
                Some(parent) => id = parent,
                None => {
                    if self.root == Some(id) || self.portal_roots.contains(&id) {
                        self.full_layout = true;
                    }
                    return;
                }
            }
        }
    }

    pub fn set_layout_boundary(&mut self, id: NodeId, size: Size) -> bool {
        if !size.w.is_finite() || !size.h.is_finite() || size.w < 0.0 || size.h < 0.0 {
            return false;
        }
        let Some(record) = self.get(id) else {
            return false;
        };
        let mut style = record.style.clone();
        style.width = crate::style::Extent::Length(crate::style::Length::Px(size.w));
        style.min_width = crate::style::Length::Px(size.w);
        style.max_width = crate::style::Length::Px(size.w);
        style.height = crate::style::Extent::Length(crate::style::Length::Px(size.h));
        style.min_height = crate::style::Length::Px(size.h);
        style.max_height = crate::style::Length::Px(size.h);
        style.flex_grow = 0.0;
        style.flex_shrink = 0.0;
        self.set_style(id, style);
        self.layout_boundaries.insert(id);
        if let Some(mut paint) = self.paint(id)
            && paint.opacity.is_none()
        {
            paint.opacity = Some(1.0);
            self.set_paint(id, paint);
        }
        self.full_layout = true;
        true
    }

    pub fn set_style(&mut self, id: NodeId, style: LayoutStyle) -> bool {
        let Some(&t) = self.tmap.get(&id.raw()) else {
            return false;
        };
        if self
            .nodes
            .get(id.raw())
            .is_some_and(|rec| rec.style == style)
        {
            return true;
        }
        if self.layout_boundaries.contains(&id) {
            self.full_layout = true;
        }
        self.taffy
            .set_style(t, crate::style::to_taffy(&style))
            .expect("taffy set_style");
        if let Some(rec) = self.nodes.get_mut(id.raw()) {
            rec.style = style;
            rec.style_identity = None;
        }
        self.mark_layout_dirty(id);
        true
    }

    /// Replace text content. Editor state (caret, selection, undo) is
    /// preserved and clamped; the Taffy measure context re-syncs from display
    /// text; layout invalidates because metrics may change.
    pub fn set_text(&mut self, id: NodeId, text: impl Into<String>) -> bool {
        let text = text.into();
        let Some(&t) = self.tmap.get(&id.raw()) else {
            return false;
        };
        let should_update = match self.nodes.get(id.raw()) {
            Some(rec) => match &rec.kind {
                NodeKind::Text(tc) => tc.text() != text,
                _ => return false,
            },
            None => return false,
        };
        if !should_update {
            return true;
        }
        let text_scale = self.text_scale;
        let (display, font_size, text_style, spans, multiline) = {
            let Some(rec) = self.nodes.get_mut(id.raw()) else {
                return false;
            };
            let NodeKind::Text(ref mut tc) = rec.kind else {
                return false;
            };
            tc.set_text(&text);
            rec.dirty_paint = true;
            (
                tc.display_text(),
                tc.font_size * text_scale,
                tc.effective_text_style_scaled(text_scale),
                tc.shaping_spans_scaled(text_scale),
                tc.multiline(),
            )
        };
        if let Some(ctx) = self.taffy.get_node_context_mut(t) {
            ctx.text = Some(Box::new(LeafText {
                text: display,
                font_size,
                text_style,
                spans,
                multiline,
                memo: None,
            }));
        }
        self.mark_layout_dirty(id);
        self.touch_paint(id);
        true
    }

    pub fn set_text_opacity(
        &mut self,
        id: NodeId,
        ranges: std::sync::Arc<[aqua_core::scene::TextOpacityRange]>,
    ) -> bool {
        let Some(rec) = self.nodes.get_mut(id.raw()) else {
            return false;
        };
        let NodeKind::Text(text) = &mut rec.kind else {
            return false;
        };
        if !valid_text_opacity(text.text(), &ranges) {
            return false;
        }
        if text.text_opacity == ranges {
            return true;
        }
        text.text_opacity = ranges;
        rec.dirty_paint = true;
        self.touch_paint(id);
        true
    }

    pub fn set_text_selection(&mut self, id: NodeId, selection: Option<Selection>) -> bool {
        let composing = self.get(id).is_some_and(|record| {
            matches!(&record.kind, NodeKind::Text(text) if matches!(&text.backing, TextBacking::Editable(editor) if editor.is_composing()))
        });
        if composing {
            return self
                .edit_text(id, |text| {
                    if let TextBacking::Editable(editor) = &mut text.backing {
                        editor.set_selection(
                            selection
                                .unwrap_or_else(|| Selection::caret_at(editor.selection().caret)),
                        );
                    }
                })
                .is_some();
        }
        let Some(record) = self.nodes.get_mut(id.raw()) else {
            return false;
        };
        let NodeKind::Text(text) = &mut record.kind else {
            return false;
        };
        match &mut text.backing {
            TextBacking::Editable(editor) => {
                editor.set_selection(
                    selection.unwrap_or_else(|| Selection::caret_at(editor.selection().caret)),
                );
            }
            TextBacking::Static(model) => {
                let boundary = |position: usize| {
                    let position = position.min(model.len_bytes());
                    if model.is_grapheme_boundary(position) {
                        position
                    } else {
                        model.prev_grapheme(position)
                    }
                };
                text.selection = selection.map(|selection| {
                    Selection::new(boundary(selection.anchor), boundary(selection.caret))
                });
            }
        }
        true
    }

    pub fn edit_editor<R>(
        &mut self,
        id: NodeId,
        edit: impl FnOnce(&mut TextEditor) -> R,
    ) -> Option<R> {
        let conventions = self.editing;
        let (result, content_changed) = {
            let record = self.nodes.get_mut(id.raw())?;
            let NodeKind::Text(text) = &mut record.kind else {
                return None;
            };
            let TextBacking::Editable(editor) = &mut text.backing else {
                return None;
            };
            editor.set_conventions(conventions);
            let revision = editor.revision();
            let composing = editor.is_composing();
            let result = edit(editor);
            (
                result,
                revision != editor.revision() || composing || editor.is_composing(),
            )
        };
        if content_changed {
            self.sync_text_leaf(id);
            self.touch_paint(id);
        }
        Some(result)
    }

    /// Run a text edit closure against a text node, then re-sync the Taffy
    /// measure context and invalidate layout. Returns `None` for unknown or
    /// non-text nodes; otherwise the closure's return value. This is the
    /// canonical low-level mutation path for bindings: a reactive effect
    /// subscribing with a target [`NodeId`] calls this (or enqueues
    /// [`UiCommand::SetText`]) instead of rebuilding any subtree.
    pub fn edit_text<R>(&mut self, id: NodeId, f: impl FnOnce(&mut TextContent) -> R) -> Option<R> {
        let out = {
            let rec = self.nodes.get_mut(id.raw())?;
            let NodeKind::Text(ref mut tc) = rec.kind else {
                return None;
            };
            let out = f(tc);
            rec.dirty_paint = true;
            out
        };
        self.sync_text_leaf(id);
        self.touch_paint(id);
        Some(out)
    }

    #[must_use]
    pub fn text_scale(&self) -> f32 {
        self.text_scale
    }

    pub fn set_text_scale(&mut self, scale: f32) -> bool {
        let next = if scale.is_finite() && scale > 0.0 {
            scale.clamp(0.5, 4.0)
        } else {
            1.0
        };
        if (self.text_scale - next).abs() < f32::EPSILON {
            return false;
        }
        self.text_scale = next;
        let text_nodes: Vec<NodeId> = self
            .nodes
            .iter()
            .filter(|(_, rec)| matches!(rec.kind, NodeKind::Text(_)))
            .map(|(raw, _)| NodeId::from_raw(raw))
            .collect();
        for id in text_nodes {
            self.sync_text_leaf(id);
            if let Some(rec) = self.nodes.get_mut(id.raw()) {
                rec.dirty_paint = true;
            }
            self.touch_paint(id);
        }
        true
    }

    /// Re-sync a text node's measure context from its display text and mark
    /// layout dirty. No-op for unknown/non-text nodes.
    pub fn sync_text_leaf(&mut self, id: NodeId) -> bool {
        let Some(&t) = self.tmap.get(&id.raw()) else {
            return false;
        };
        let Some(rec) = self.nodes.get(id.raw()) else {
            return false;
        };
        let NodeKind::Text(ref tc) = rec.kind else {
            return false;
        };
        let text_scale = self.text_scale;
        if let Some(ctx) = self.taffy.get_node_context_mut(t) {
            ctx.text = Some(Box::new(LeafText {
                text: tc.display_text(),
                font_size: tc.font_size * text_scale,
                text_style: tc.effective_text_style_scaled(text_scale),
                spans: tc.shaping_spans_scaled(text_scale),
                multiline: tc.multiline(),
                memo: None,
            }));
        }
        self.mark_layout_dirty(id);
        true
    }

    pub fn sync_text_leaf_if_changed(&mut self, id: NodeId) -> bool {
        let Some(&t) = self.tmap.get(&id.raw()) else {
            return false;
        };
        let text_scale = self.text_scale;
        let unchanged = match (
            self.nodes.get(id.raw()).map(|rec| &rec.kind),
            self.taffy
                .get_node_context(t)
                .and_then(|ctx| ctx.text.as_ref()),
        ) {
            (Some(NodeKind::Text(tc)), Some(leaf)) => {
                leaf.multiline == tc.multiline()
                    && leaf.font_size == tc.font_size * text_scale
                    && leaf.text == tc.display_text()
                    && leaf.text_style == tc.effective_text_style_scaled(text_scale)
                    && leaf.spans == tc.shaping_spans_scaled(text_scale)
            }
            _ => false,
        };
        if unchanged {
            return true;
        }
        self.sync_text_leaf(id)
    }

    /// Scroll clamping target: content size if measured, else the viewport
    /// (offset forced to zero).
    fn scroll_max(&self, id: NodeId) -> Point {
        let rect = self.rect(id).map(|r| r.size()).unwrap_or(Size::ZERO);
        let content = self.content_size(id).unwrap_or(Size::ZERO);
        Point::new((content.w - rect.w).max(0.0), (content.h - rect.h).max(0.0))
    }

    #[must_use]
    pub fn scroll_limit(&self, id: NodeId) -> Point {
        self.scroll_max(id)
    }

    /// Scroll offset of a scroll node (`None` for unknown/non-scroll nodes).
    /// The collection driver reads this as the single source of truth for
    /// the visible window — virtualization follows actual scroll offsets,
    /// never shadow state.
    #[must_use]
    pub fn scroll_offset(&self, id: NodeId) -> Option<Point> {
        match self.nodes.get(id.raw()) {
            Some(rec) => match rec.kind {
                NodeKind::Scroll(ref s) => Some(s.offset),
                _ => None,
            },
            None => None,
        }
    }

    pub fn scroll_into_view(&mut self, node: NodeId) -> bool {
        let shift = |start: f32, end: f32, view_start: f32, view_end: f32| {
            if start < view_start {
                start - view_start
            } else if end > view_end {
                (end - view_end).min(start - view_start)
            } else {
                0.0
            }
        };
        let mut moved = false;
        let mut current = self.nodes.get(node.raw()).and_then(|record| record.parent);
        while let Some(ancestor) = current {
            if let (Some(offset), Some(view), Some(target)) = (
                self.scroll_offset(ancestor),
                self.visual_rect(ancestor),
                self.visual_rect(node),
            ) {
                let dx = shift(target.x, target.right(), view.x, view.right());
                let dy = shift(target.y, target.bottom(), view.y, view.bottom());
                if dx != 0.0 || dy != 0.0 {
                    moved |= self.scroll_to(ancestor, Point::new(offset.x + dx, offset.y + dy));
                }
            }
            current = self
                .nodes
                .get(ancestor.raw())
                .and_then(|record| record.parent);
        }
        moved
    }

    pub fn scroll_to(&mut self, id: NodeId, offset: Point) -> bool {
        let max = self.scroll_max(id);
        let clamped = Point::new(offset.x.clamp(0.0, max.x), offset.y.clamp(0.0, max.y));
        let applied = match self.nodes.get_mut(id.raw()) {
            Some(rec) => match rec.kind {
                NodeKind::Scroll(ref mut s) => {
                    if s.offset == clamped {
                        return false;
                    }
                    s.offset = clamped;
                    rec.dirty_paint = true;
                    true
                }
                _ => false,
            },
            None => false,
        };
        if applied {
            self.invalidate_region_layout(id);
            match self.scroll_stays_in_window(id, clamped) {
                true => {
                    self.scroll_patches += 1;
                    self.content_version += 1;
                    self.invalidate_fill_changes();
                    let rev = self.content_version;
                    if let Some(rec) = self.nodes.get_mut(id.raw()) {
                        rec.paint_rev = rev;
                    }
                }
                false => self.touch_paint(id),
            }
        }
        applied
    }

    fn scroll_stays_in_window(&self, id: NodeId, offset: Point) -> bool {
        let generation = self.emit_generation.get();
        self.scroll_state
            .borrow()
            .get(&id.raw())
            .is_some_and(|slot| {
                slot.generation == generation
                    && !slot.volatile
                    && rect_contains_rect(slot.window, slot.view.translate(offset.x, offset.y))
            })
    }

    #[must_use]
    pub fn scene_version(&self) -> u64 {
        self.content_version - self.scroll_patches
    }

    #[must_use]
    pub fn scroll_revision(&self) -> u64 {
        self.scroll_patches
    }

    #[must_use]
    pub fn scroll_translate_op(&self, node: NodeId) -> Option<u32> {
        let generation = self.emit_generation.get();
        self.scroll_state
            .borrow()
            .get(&node.raw())
            .filter(|slot| slot.generation == generation)
            .map(|slot| slot.op)
    }

    pub fn scroll_translations(&self) -> Vec<(NodeId, DisplayItem)> {
        let generation = self.emit_generation.get();
        self.scroll_state
            .borrow()
            .iter()
            .filter(|(_, slot)| slot.generation == generation)
            .filter_map(|(raw, _)| {
                let node = NodeId::from_raw(*raw);
                let offset = self.scroll_offset(node)?;
                Some((
                    node,
                    DisplayItem::PushTransform(Transform2D::translate(-offset.x, -offset.y)),
                ))
            })
            .collect()
    }

    fn collect_dirty_layout(&self, root: NodeId) -> HashSet<RawId> {
        let mut dirty = HashSet::new();
        let mut visited = 0usize;
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            visited += 1;
            let Some(&t) = self.tmap.get(&id.raw()) else {
                continue;
            };
            if !self.taffy.dirty(t).unwrap_or(true) {
                continue;
            }
            dirty.insert(id.raw());
            if let Some(rec) = self.nodes.get(id.raw()) {
                stack.extend(rec.children.iter().copied());
            }
        }
        self.layout_visited.set(self.layout_visited.get() + visited);
        dirty
    }

    fn sync_layout_styles(&mut self, dirty: &HashSet<RawId>) -> Result<(), String> {
        if self.layout_pixel_scale.is_none() && !self.layout_styles_dirty {
            return Ok(());
        }
        self.sync_styles_of(dirty, self.layout_styles_dirty)?;
        self.layout_styles_dirty = false;
        Ok(())
    }

    fn sync_styles_of(&mut self, dirty: &HashSet<RawId>, full: bool) -> Result<(), String> {
        if self.layout_pixel_scale.is_none() && !full {
            return Ok(());
        }
        for &id in dirty {
            let Some(record) = self.nodes.get(id) else {
                continue;
            };
            if !full && !record.dirty_layout {
                continue;
            }
            let Some(&node) = self.tmap.get(&id) else {
                continue;
            };
            let style = match self.layout_pixel_scale {
                Some(scale) => {
                    let mut style = crate::layout::editor::to_taffy(&record.style, scale);
                    let paint = match &record.kind {
                        NodeKind::Box(content) => content.paint_ref(),
                        _ => std::borrow::Cow::Borrowed(record.paint()),
                    };
                    let widths = paint.hsla_border.map(|border| border.widths).or_else(|| {
                        paint.border.map(|border| {
                            paint
                                .border_widths
                                .unwrap_or_else(|| aqua_core::Insets::uniform(border.width))
                        })
                    });
                    if let Some(widths) = widths {
                        style.border = crate::layout::editor::border_to_taffy(widths, scale);
                    }
                    style
                }
                None => crate::style::to_taffy(&record.style),
            };
            if self
                .taffy
                .style(node)
                .map_err(|error| format!("taffy style failed: {error:?}"))?
                != &style
            {
                self.taffy
                    .set_style(node, style)
                    .map_err(|error| format!("taffy set_style failed: {error:?}"))?;
            }
        }
        Ok(())
    }

    fn commit_layout(
        &mut self,
        root: NodeId,
        dirty: &HashSet<RawId>,
        scale: Option<f32>,
        device_scale: f32,
        origin: Point,
    ) -> (usize, usize) {
        if self.root == Some(root) {
            self.last_hit.take();
        }
        let mut committed = 0usize;
        let mut visited = 0usize;
        let mut stack = vec![(root, origin.x, origin.y)];
        while let Some((id, ox, oy)) = stack.pop() {
            visited += 1;
            let Some(&t) = self.tmap.get(&id.raw()) else {
                continue;
            };
            let Ok(layout) = self.taffy.layout(t) else {
                continue;
            };
            let x = ox + layout.location.x;
            let y = oy + layout.location.y;
            let rect = match scale {
                Some(scale) => crate::layout::editor::snap_absolute_bounds(
                    Point::new(x, y),
                    Size::new(layout.size.width, layout.size.height),
                    scale,
                ),
                None => Rect::from_origin_size(
                    Point::new(x, y),
                    Size::new(layout.size.width, layout.size.height),
                ),
            };
            let Some(record) = self.nodes.get_mut(id.raw()) else {
                continue;
            };
            let previous = record.bounds.replace(rect);
            let moved = previous != Some(rect);
            if moved {
                if let Some(hit) = self.last_hit.get()
                    && (rect.contains(hit.at)
                        || previous.is_some_and(|old| old.contains(hit.at))
                        || hit.target == Some(id))
                {
                    self.last_hit.take();
                }
                self.note_paint_change(id);
            }
            let was_dirty = dirty.contains(&id.raw());
            if !moved && !was_dirty {
                continue;
            }
            committed += 1;
            self.trace_work(id, crate::program::WorkStage::LayoutCommitted);
            let anchor_shift =
                previous.and_then(|old| self.scroll_anchor_shift(id, old, device_scale));
            let Some(rec) = self.nodes.get_mut(id.raw()) else {
                continue;
            };
            rec.dirty_layout = false;
            rec.dirty_paint = false;
            let is_scroll = matches!(rec.kind, NodeKind::Scroll(_));
            let children = rec.children.clone();
            if is_scroll {
                let mut extent = Size::ZERO;
                for c in &children {
                    if let Some(&ct) = self.tmap.get(&c.raw())
                        && let Ok(cl) = self.taffy.layout(ct)
                    {
                        extent.w = extent.w.max(cl.location.x + cl.size.width);
                        extent.h = extent.h.max(cl.location.y + cl.size.height);
                    }
                }
                let extent = Size::new(extent.w / device_scale, extent.h / device_scale);
                self.content.insert(id.raw(), extent);
                if let NodeKind::Scroll(scroll) = &mut rec.kind {
                    if let Some(shift) = anchor_shift {
                        scroll.offset =
                            Point::new(scroll.offset.x + shift.x, scroll.offset.y + shift.y);
                    }
                    scroll.offset.x = scroll.offset.x.clamp(0.0, (extent.w - rect.w).max(0.0));
                    scroll.offset.y = scroll.offset.y.clamp(0.0, (extent.h - rect.h).max(0.0));
                }
            }
            for c in children.into_iter().rev() {
                stack.push((c, x, y));
            }
        }
        (committed, visited)
    }

    fn scroll_anchor(&self, scroll: NodeId, view: Rect) -> Option<NodeId> {
        let overlaps = |bounds: Rect| {
            bounds.bottom() > view.y
                && bounds.y < view.bottom()
                && bounds.right() > view.x
                && bounds.x < view.right()
        };
        let mut candidates = self.nodes.get(scroll.raw())?.children.as_slice();
        let mut anchor = None;
        while let Some((node, record, bounds)) = candidates.iter().find_map(|child| {
            let record = self.nodes.get(child.raw())?;
            record
                .bounds
                .filter(|bounds| overlaps(*bounds))
                .map(|bounds| (*child, record, bounds))
        }) {
            anchor = Some(node);
            if bounds.y >= view.y
                || record.children.is_empty()
                || matches!(record.kind, NodeKind::Scroll(_))
            {
                break;
            }
            candidates = record.children.as_slice();
        }
        anchor
    }

    fn scroll_anchor_shift(&self, scroll: NodeId, old: Rect, device_scale: f32) -> Option<Point> {
        let record = self.nodes.get(scroll.raw())?;
        let NodeKind::Scroll(content) = &record.kind else {
            return None;
        };
        let in_collection = |node: Option<NodeId>| {
            node.and_then(|node| self.nodes.get(node.raw()))
                .is_some_and(|record| record.semantics.collection.is_some())
        };
        if content.offset == Point::ZERO
            || in_collection(Some(scroll))
            || in_collection(record.parent)
        {
            return None;
        }
        let view = Rect::from_origin_size(
            Point::new(old.x + content.offset.x, old.y + content.offset.y),
            old.size(),
        );
        let anchor = self.scroll_anchor(scroll, view)?;
        let before = self.nodes.get(anchor.raw())?.bounds?;
        let mut placed = Point::ZERO;
        let mut current = anchor;
        while current != scroll {
            let layout = self.taffy.layout(*self.tmap.get(&current.raw())?).ok()?;
            placed = Point::new(placed.x + layout.location.x, placed.y + layout.location.y);
            current = self.nodes.get(current.raw())?.parent?;
        }
        let shift = Point::new(
            placed.x / device_scale - (before.x - old.x),
            placed.y / device_scale - (before.y - old.y),
        );
        let pixel = 1.0 / device_scale;
        (shift.x.abs() >= pixel || shift.y.abs() >= pixel).then_some(shift)
    }

    pub fn compute_layout(
        &mut self,
        viewport: Size,
        measurer: &dyn TextMeasurer,
    ) -> Result<(), String> {
        self.shaping_profile = measurer.shaping_profile();
        let drained = self.sink.len();
        self.drain_commands();
        if self.last_viewport == Some(viewport)
            && self.layout_version == self.committed_layout
            && self.root.is_some()
        {
            self.last_stats = FrameStats {
                layout_skipped: true,
                commands_drained: drained,
                nodes_measured: 0,
                nodes_traversed: 0,
                nodes_visited: 0,
                scene_ops: self.last_stats.scene_ops,
                content_version: self.content_version,
            };
            return Ok(());
        }
        let Some(root) = self.root else {
            return Ok(());
        };
        let Some(&troot) = self.tmap.get(&root.raw()) else {
            return Err("root has no taffy node".into());
        };
        if !self.full_layout
            && !self.layout_styles_dirty
            && self.last_viewport == Some(viewport)
            && !self.pending_boundaries.is_empty()
        {
            self.compute_boundary_layouts(viewport, measurer)?;
            return Ok(());
        }
        let visited_before = self.layout_visited.get();
        let drained = self.sink.len();
        self.drain_commands();
        let mut dirty = self.collect_dirty_layout(root);
        self.sync_layout_styles(&dirty)?;
        dirty.extend(self.laid_ahead.drain());
        self.release_replaced_hoist_guards();
        let mut nodes_measured = 0;
        let scale = self.layout_pixel_scale;
        let device_scale = scale.unwrap_or(1.0);
        self.taffy
            .compute_layout_with_measure(
                troot,
                taffy::geometry::Size {
                    width: AvailableSpace::Definite(viewport.w * device_scale),
                    height: AvailableSpace::Definite(viewport.h * device_scale),
                },
                leaf_measure(measurer, scale, &mut nodes_measured),
            )
            .map_err(|e| format!("taffy layout failed: {e:?}"))?;
        self.release_hoist_guards();
        let (committed, commit_visited) =
            self.commit_layout(root, &dirty, scale, device_scale, Point::ZERO);
        self.layout_visited
            .set(self.layout_visited.get() + commit_visited);
        self.committed_layout = self.layout_version;
        self.last_viewport = Some(viewport);
        self.pending_boundaries.clear();
        self.full_layout = false;
        self.layout_work.passes += 1;
        self.layout_work.measured += nodes_measured;
        self.layout_work.committed += committed;
        self.last_stats = FrameStats {
            layout_skipped: false,
            commands_drained: drained,
            nodes_measured,
            nodes_traversed: committed,
            nodes_visited: self.layout_visited.get() - visited_before,
            scene_ops: self.last_stats.scene_ops,
            content_version: self.content_version,
        };
        Ok(())
    }

    fn compute_boundary_layouts(
        &mut self,
        viewport: Size,
        measurer: &dyn TextMeasurer,
    ) -> Result<(), String> {
        self.release_replaced_hoist_guards();
        let mut roots: Vec<_> = self.pending_boundaries.iter().copied().collect();
        roots.sort_unstable_by_key(|node| (node.raw().index, node.raw().generation));
        let mut measured = 0;
        let mut committed = 0;
        let before = self.layout_visited.get();
        let scale = self.layout_pixel_scale;
        let device_scale = scale.unwrap_or(1.0);
        let roots_count = roots.len();
        for root in roots {
            let node = self.tmap[&root.raw()];
            let rect = self
                .rect(root)
                .expect("layout boundaries have committed bounds");
            let position = self
                .taffy
                .layout(node)
                .map_err(|error| error.to_string())?
                .location;
            let origin = Point::new(
                rect.x * device_scale - position.x,
                rect.y * device_scale - position.y,
            );
            let mut dirty = self.collect_dirty_layout(root);
            self.sync_layout_styles(&dirty)?;
            dirty.extend(self.laid_ahead.iter().copied());
            self.taffy
                .compute_contained_layout_with_measure(
                    node,
                    leaf_measure(measurer, scale, &mut measured),
                )
                .map_err(|error| error.to_string())?;
            let (count, visited) = self.commit_layout(root, &dirty, scale, device_scale, origin);
            committed += count;
            self.layout_visited.set(self.layout_visited.get() + visited);
        }
        self.layout_work.passes += roots_count;
        self.layout_work.measured += measured;
        self.layout_work.committed += committed;
        self.pending_boundaries.clear();
        self.laid_ahead.clear();
        self.committed_layout = self.layout_version;
        self.last_viewport = Some(viewport);
        self.last_stats = FrameStats {
            layout_skipped: false,
            commands_drained: 0,
            nodes_measured: measured,
            nodes_traversed: committed,
            nodes_visited: self.layout_visited.get() - before,
            scene_ops: self.last_stats.scene_ops,
            content_version: self.content_version,
        };
        Ok(())
    }

    /// Emit painter-ordered scene ops for the committed layout. Records
    /// op counts into [`UiTree::last_stats`]; hosts compare
    /// [`UiTree::content_version`] across frames and skip re-emission (and
    /// the renderer's no-op-write elision skips unchanged nodes) instead of
    /// rebuilding scene state per frame.
    pub fn run_deferred_canvas_actions(&mut self) -> usize {
        let actions = std::mem::take(&mut *self.deferred_canvas_actions.borrow_mut());
        let mut delivered = 0;
        for item in actions {
            let live = self.get(item.node).is_some_and(|record| {
                matches!(&record.kind, NodeKind::Canvas(canvas) if canvas.painter == Some(item.painter))
            }) && self.painters.get(&item.painter).is_some_and(|painter| Rc::ptr_eq(&painter.token, &item.token));
            if live {
                (item.action)();
                delivered += 1;
            }
        }
        delivered
    }

    pub fn emit_scene(&mut self) -> Vec<(NodeId, DisplayItem)> {
        self.emission_contexts
            .borrow_mut()
            .resize(self.nodes.capacity_slots(), None);
        if !self.prepaints.is_empty() {
            for node in self.traverse() {
                if let Some(callback) = self.prepaints.get(&node.raw()) {
                    callback(self, node);
                }
            }
        }
        let mut out = Vec::with_capacity(self.last_stats.scene_ops);
        let generation = self.emit_generation.get() + 1;
        self.emit_generation.set(generation);
        if let Some(root) = self.root {
            self.emit_node(
                root,
                Point::ZERO,
                None,
                None,
                Transform2D::IDENTITY,
                true,
                &mut out,
            );
        }
        for portal in &self.portal_order {
            self.emit_node(
                *portal,
                Point::ZERO,
                None,
                None,
                Transform2D::IDENTITY,
                true,
                &mut out,
            );
        }
        self.scroll_state
            .borrow_mut()
            .retain(|_, slot| slot.generation == generation);
        self.last_stats.scene_ops = out.len();
        self.last_stats.content_version = self.content_version;
        self.paint_changes.clear();
        self.own_paint_changes.clear();
        self.paint_coverage = crate::incremental::PaintCoverage::Sparse;
        out
    }

    pub fn dispose_regions(&mut self) {
        self.regions.clear();
        self.region_layouts.clear();
        self.pending_region_layouts.clear();
    }

    pub fn layout_work(&self) -> crate::incremental::LayoutWork {
        self.layout_work
    }

    pub fn install_region(
        &mut self,
        node: NodeId,
        mut region: Box<dyn crate::region::MountedRegion>,
    ) {
        if self.regions.remove(&node).is_some() {
            let children = self.content_children(node);
            self.remove_children_batch(node, &children);
        }
        if let Err(error) = region.update(self) {
            self.region_errors.push(error);
        }
        if region.needs_layout() {
            self.region_layouts.insert(node);
            self.pending_region_layouts.insert(node);
        }
        self.regions.insert(node, region);
    }

    fn invalidate_region_layout(&mut self, node: NodeId) {
        let mut cursor = Some(node);
        while let Some(id) = cursor {
            if self.region_layouts.contains(&id) {
                self.pending_region_layouts.insert(id);
            }
            cursor = self.get(id).and_then(|record| record.parent);
        }
    }

    pub fn layout_regions(
        &mut self,
        viewport: Size,
        measurer: &dyn TextMeasurer,
    ) -> Result<(), String> {
        if self.laying_regions {
            return Ok(());
        }
        self.drain_commands();
        if let Some(error) = self.region_errors.pop() {
            return Err(error);
        }
        if self.region_viewport != Some(viewport) {
            self.pending_region_layouts
                .extend(self.region_layouts.iter().copied());
            self.region_viewport = Some(viewport);
        }
        self.laying_regions = true;
        let mut processed = HashSet::new();
        let result = (|| {
            loop {
                let mut nodes: Vec<_> = std::mem::take(&mut self.pending_region_layouts)
                    .into_iter()
                    .filter(|node| !processed.contains(node))
                    .collect();
                if nodes.is_empty() {
                    break;
                }
                nodes.sort_unstable_by_key(|node| (node.raw().index, node.raw().generation));
                for node in nodes {
                    processed.insert(node);
                    if let Some(mut region) = self.regions.remove(&node) {
                        self.layout_work.regions += 1;
                        let result = region.layout(self, viewport, measurer);
                        if self.get(node).is_some() {
                            self.regions.insert(node, region);
                        }
                        result?;
                    }
                }
            }
            Ok(())
        })();
        self.laying_regions = false;
        result
    }

    fn refresh_text_index(&mut self) {
        for node in std::mem::take(&mut self.text_index.candidates) {
            let (viewport, selection) = match self.get(node).map(|record| &record.kind) {
                Some(NodeKind::Text(text)) => (
                    text.viewport_scroll_max.is_some(),
                    text.selection_source.is_some(),
                ),
                _ => (false, false),
            };
            if viewport || self.text_index.viewport.contains(&node) {
                self.text_index.revision = self.text_index.revision.wrapping_add(1);
            }
            match viewport {
                true => {
                    self.text_index.viewport.insert(node);
                }
                false => {
                    self.text_index.viewport.remove(&node);
                }
            }
            if selection || self.text_index.selection.contains(&node) {
                self.text_index.selection_changes.insert(node);
            }
            match selection {
                true => {
                    self.text_index.selection.insert(node);
                }
                false => {
                    self.text_index.selection.remove(&node);
                }
            }
        }
    }

    pub fn viewport_cap_nodes(&mut self) -> (u64, Vec<NodeId>) {
        self.refresh_text_index();
        (
            self.text_index.revision,
            self.text_index.viewport.iter().copied().collect(),
        )
    }

    pub fn selection_binding_nodes(&mut self, reset: bool) -> Vec<NodeId> {
        self.refresh_text_index();
        let mut nodes = std::mem::take(&mut self.text_index.selection_changes);
        if reset {
            nodes.extend(self.text_index.selection.iter().copied());
        }
        nodes.into_iter().collect()
    }

    pub fn trace_work(&self, node: NodeId, stage: crate::program::WorkStage) {
        if !self.update_log.enabled() {
            return;
        }
        let mut sources = Vec::new();
        let mut cursor = Some(node);
        while let Some(id) = cursor {
            for cause in self.update_log.causes(id) {
                if !sources.contains(&cause) {
                    sources.push(cause);
                }
            }
            cursor = self.get(id).and_then(|record| record.parent);
        }
        self.update_log.work(node, stage, sources);
    }

    pub fn finish_update_traces(&self) {
        self.update_log.finish();
    }

    pub fn update_log(&self) -> crate::program::UpdateLog {
        self.update_log.clone()
    }

    pub fn set_bound_text_color(&mut self, node: NodeId, color: Oklch) -> bool {
        if !self
            .get(node)
            .is_some_and(|record| matches!(record.kind, NodeKind::Text(_)))
        {
            return false;
        }
        let before = self.content_version;
        self.apply_bound_color(node, color);
        self.content_version != before
    }

    pub fn pending_paint_nodes(&self) -> Vec<NodeId> {
        match self.paint_coverage {
            crate::incremental::PaintCoverage::Sparse => {
                self.paint_changes.iter().copied().collect()
            }
            crate::incremental::PaintCoverage::Full => self.traverse(),
        }
    }

    pub fn emit_dirty_fragments(&mut self) -> Option<crate::incremental::SceneFragments> {
        if self.paint_coverage == crate::incremental::PaintCoverage::Full
            || !self.prepaints.is_empty()
            || self.paint_changes.is_empty()
        {
            return None;
        }
        let dirty = &self.paint_changes;
        let mut roots = Vec::new();
        for node in dirty.iter().copied() {
            let mut parent = self.get(node)?.parent;
            let mut covered = false;
            while let Some(id) = parent {
                if dirty.contains(&id) && !self.own_paint_changes.contains(&id) {
                    covered = true;
                    break;
                }
                parent = self.get(id)?.parent;
            }
            if !covered {
                roots.push(node);
            }
        }
        roots.sort_unstable_by_key(|node| (node.raw().index, node.raw().generation));
        let mut out = Vec::new();
        let mut nodes = Vec::new();
        let mut replacements = Vec::new();
        for node in roots {
            let context = self
                .emission_contexts
                .borrow()
                .get(node.raw().index as usize)
                .copied()
                .flatten()
                .filter(|entry| entry.node == node && entry.epoch == self.emit_generation.get())?
                .context;
            let include_children = !self.own_paint_changes.contains(&node);
            let mut stack = vec![node];
            while let Some(id) = stack.pop() {
                nodes.push(id);
                if let Some(slot) = self
                    .emission_contexts
                    .borrow_mut()
                    .get_mut(id.raw().index as usize)
                {
                    *slot = None;
                }
                if include_children {
                    stack.extend(self.get(id)?.children.iter().copied());
                }
            }
            let start = out.len();
            self.emit_node(
                node,
                context.scrolled,
                context.clip,
                context.cull,
                context.transform,
                include_children,
                &mut out,
            );
            replacements.push((node, start..out.len()));
        }
        self.paint_changes.clear();
        self.own_paint_changes.clear();
        Some(crate::incremental::SceneFragments {
            nodes,
            roots: replacements,
            items: out,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_node(
        &self,
        id: NodeId,
        scrolled: Point,
        clip: Option<Rect>,
        cull: Option<Rect>,
        inherited_transform: Transform2D,
        include_children: bool,
        out: &mut Vec<(NodeId, DisplayItem)>,
    ) {
        let Some(rec) = self.nodes.get(id.raw()) else {
            return;
        };
        {
            let mut contexts = self.emission_contexts.borrow_mut();
            let index = id.raw().index as usize;
            if index >= contexts.len() {
                contexts.resize(index + 1, None);
            }
            contexts[index] = Some(crate::incremental::CachedEmissionContext {
                node: id,
                epoch: self.emit_generation.get(),
                context: crate::incremental::EmissionContext {
                    scrolled,
                    clip,
                    cull,
                    transform: inherited_transform,
                },
            });
        }
        self.visited.set(self.visited.get() + 1);
        let Some(rect) = rec.bounds else {
            return;
        };
        let paint = match &rec.kind {
            NodeKind::Box(content) => content.paint_ref().into_owned(),
            _ => rec.paint().clone(),
        };
        let forced = self.motion_groups.get(&id).copied().unwrap_or_default();
        let group_transform = paint
            .transform
            .or(forced.translate.then_some(Transform2D::IDENTITY));
        let group_opacity = paint.opacity.or(forced.opacity.then_some(1.0));
        let transform = group_transform.map(|transform| {
            Transform2D::translate(-rect.x, -rect.y)
                .then(transform)
                .then(Transform2D::translate(rect.x, rect.y))
        });
        let world = transform.map_or(inherited_transform, |transform| {
            transform.then(inherited_transform)
        });
        let visual_rect = rect.transform(world);
        let footprint = paint
            .shadows
            .iter()
            .fold(rect, |bounds, shadow| bounds.union(shadow.bounds(rect)));
        let footprint = paint.hsla_shadows.iter().fold(footprint, |bounds, shadow| {
            bounds.union(shadow.bounds(rect))
        });
        let footprint = if let Some(shadow) = paint.shadow {
            let pad = 3.0 * shadow.blur.max(0.0);
            footprint.union(Rect::from_edges(
                rect.x + shadow.dx - pad,
                rect.y + shadow.dy - pad,
                rect.right() + shadow.dx + pad,
                rect.bottom() + shadow.dy + pad,
            ))
        } else {
            footprint
        };
        let visual_footprint = footprint.transform(world);
        if cull.is_some_and(|cull| cull.intersect(visual_footprint).is_empty())
            && Some(id) != self.root
            && !paint.shadows.iter().any(|layer| !layer.inset)
            && !paint.hsla_shadows.iter().any(|layer| !layer.inset)
            && paint.shadow.is_none()
            && !matches!(&rec.kind, NodeKind::Canvas(_))
            && (paint.clip || matches!(&rec.kind, NodeKind::Scroll(_)) || rec.children.is_empty())
        {
            return;
        }
        let start = out.len();
        if let Some(transform) = transform {
            out.push((id, DisplayItem::PushTransform(transform)));
        }
        if let Some(pulse) = paint.quad_pulse {
            out.push((id, DisplayItem::PushQuadPulse(pulse)));
        }
        if let Some(radius) = paint.content_blur {
            out.push((
                id,
                DisplayItem::PushContentBlur {
                    bounds: rect,
                    radius,
                },
            ));
        }
        if let Some(map) = paint.text_color_map {
            out.push((id, DisplayItem::PushTextColorMap(map)));
        }
        if let Some(map) = paint.hsl_text_color_map {
            out.push((id, DisplayItem::PushHslTextColorMap(map)));
        }
        if let Some(shimmer) = paint.hsl_text_shimmer {
            out.push((id, DisplayItem::PushHslTextShimmer(shimmer)));
        }
        let own_shimmer = paint.text_shimmer.filter(|_| rect.w > 0.0);
        if let Some(shimmer) = own_shimmer {
            out.push((id, DisplayItem::PushHslTextShimmer(shimmer.over(rect))));
        }
        if let Some(opacity) = group_opacity {
            out.push((id, DisplayItem::PushOpacity(opacity)));
        }
        let own_radius = paint.radius.resolve(rect.size());
        let corners = paint
            .corners
            .unwrap_or_else(|| aqua_core::geometry::CornerRadii::uniform(own_radius));
        for layer in paint.shadows.iter().filter(|layer| !layer.inset) {
            out.push((
                id,
                DisplayItem::Shadow {
                    bounds: rect,
                    corners,
                    layer: *layer,
                },
            ));
        }
        for layer in paint.hsla_shadows.iter().filter(|layer| !layer.inset) {
            out.push((
                id,
                DisplayItem::HslaShadow {
                    bounds: rect,
                    corners,
                    layer: *layer,
                },
            ));
        }
        if let Some(background) = paint.background_paint {
            out.push((
                id,
                DisplayItem::BackgroundPaint {
                    bounds: rect,
                    corners,
                    background,
                },
            ));
        }
        let native_fill = match &rec.kind {
            NodeKind::Box(content) if !self.encoded_paint => content.srgba(),
            _ => None,
        };
        let shaped = paint.background_paint.is_some()
            || paint.hsla_border.is_some()
            || !paint.hsla_shadows.is_empty()
            || self.encoded_paint
            || corners.top_left != corners.top_right
            || corners.top_left != corners.bottom_right
            || corners.top_left != corners.bottom_left
            || paint.border_widths.is_some()
            || paint.border_dashed;
        if let Some(fill) = native_fill {
            out.push((id, DisplayItem::SrgbaRect { bounds: rect, fill }));
        } else if shaped {
            if let Some(shadow) = paint.shadow {
                out.push((
                    id,
                    DisplayItem::Rect {
                        bounds: rect,
                        radius: corners.top_left,
                        fill: Oklch::TRANSPARENT,
                        border_width: 0.0,
                        border_color: Oklch::TRANSPARENT,
                        shadow: Some((shadow.dx, shadow.dy, shadow.blur, shadow.color)),
                    },
                ));
            }
            if let Some(fill) = paint.fill {
                out.push((
                    id,
                    DisplayItem::Quad {
                        bounds: rect,
                        corners,
                        fill,
                        border_widths: aqua_core::Insets::uniform(0.0),
                        border_color: Oklch::TRANSPARENT,
                        dashed: false,
                    },
                ));
            }
        } else {
            if paint.fill.is_some() || paint.border.is_some() || paint.shadow.is_some() {
                out.push((
                    id,
                    DisplayItem::Rect {
                        bounds: rect,
                        radius: paint.corners.map_or(own_radius, |r| r.top_left),
                        fill: paint.fill.unwrap_or(Oklch::TRANSPARENT),
                        border_width: if paint.shadows.is_empty() {
                            paint.border.map_or(0.0, |x| x.width)
                        } else {
                            0.0
                        },
                        border_color: paint.border.map_or(Oklch::TRANSPARENT, |x| x.color),
                        shadow: paint.shadow.map(|s| (s.dx, s.dy, s.blur, s.color)),
                    },
                ));
            }
        }
        for layer in paint.shadows.iter().filter(|layer| layer.inset) {
            out.push((
                id,
                DisplayItem::Shadow {
                    bounds: rect,
                    corners,
                    layer: *layer,
                },
            ));
        }
        for layer in paint.hsla_shadows.iter().filter(|layer| layer.inset) {
            out.push((
                id,
                DisplayItem::HslaShadow {
                    bounds: rect,
                    corners,
                    layer: *layer,
                },
            ));
        }
        let clips = paint.clip || matches!(&rec.kind, NodeKind::Scroll(_));
        let child_clip = if clips {
            Some(clip.map_or(visual_rect, |c| c.intersect(visual_rect)))
        } else {
            clip
        };
        let scroll_offset = match &rec.kind {
            NodeKind::Scroll(s) => Some(s.offset),
            _ => None,
        };
        let (child_world, child_cull) = match scroll_offset {
            Some(scroll) => {
                let child_world = Transform2D::translate(-scroll.x, -scroll.y).then(world);
                let visible = rect.translate(scroll.x, scroll.y);
                let overscan = (rect.h * 0.5).clamp(SCROLL_OVERSCAN_MIN, SCROLL_OVERSCAN_MAX);
                let generation = self.emit_generation.get();
                let window = {
                    let mut slots = self.scroll_state.borrow_mut();
                    let window = slots
                        .get(&id.raw())
                        .map(|slot| slot.window)
                        .filter(|window| rect_contains_rect(*window, visible))
                        .unwrap_or_else(|| visible.inflate(overscan));
                    slots.insert(
                        id.raw(),
                        ScrollSlot {
                            view: rect,
                            window,
                            op: 0,
                            volatile: false,
                            generation,
                        },
                    );
                    window
                };
                (child_world, Some(window.transform(child_world)))
            }
            None => (
                world,
                match clips {
                    true => Some(cull.map_or(visual_rect, |c| c.intersect(visual_rect))),
                    false => cull,
                },
            ),
        };
        if clips {
            out.push((
                id,
                if let Some(clip_path) = &paint.clip_path {
                    DisplayItem::PushPathClip {
                        bounds: rect,
                        path: std::sync::Arc::new(aqua_core::vector::VectorPath {
                            commands_local: clip_path.fitted(rect.size()),
                            origin_window_logical: rect.origin(),
                            element_transform: Transform2D::IDENTITY,
                            style: aqua_core::vector::PathPaint::Fill {
                                rule: aqua_core::vector::FillRule::NonZero,
                            },
                            background: aqua_core::BackgroundPaint::Solid(aqua_core::Hsla {
                                h: 0.0,
                                s: 0.0,
                                l: 1.0,
                                a: 1.0,
                            }),
                        }),
                    }
                } else if self.encoded_paint {
                    encoded_clip(rect, corners, &paint, self.layout_pixel_scale)
                } else if shaped {
                    DisplayItem::PushRoundedClip {
                        bounds: rect,
                        corners,
                    }
                } else {
                    DisplayItem::PushClip {
                        bounds: rect,
                        radius: corners.top_left,
                    }
                },
            ));
        }
        if let Some(scroll) = scroll_offset {
            if let Some(slot) = self.scroll_state.borrow_mut().get_mut(&id.raw()) {
                slot.op = (out.len() - start) as u32;
            }
            out.push((
                id,
                DisplayItem::PushTransform(Transform2D::translate(-scroll.x, -scroll.y)),
            ));
        }
        match &rec.kind {
            NodeKind::Box(_) | NodeKind::Scroll(_) => {}
            NodeKind::Text(t) => {
                let raw_color = if t.is_placeholder() {
                    t.hsla_placeholder_color.or_else(|| {
                        if t.placeholder_color.is_some() || t.hsl_placeholder_color.is_some() {
                            None
                        } else {
                            t.text_style.hsla_color.map(|[h, s, l, a]| aqua_core::Hsla {
                                h,
                                s,
                                l,
                                a,
                            })
                        }
                    })
                } else {
                    t.text_style
                        .hsla_color
                        .map(|[h, s, l, a]| aqua_core::Hsla { h, s, l, a })
                };
                let source_color = if t.is_placeholder() {
                    t.hsl_placeholder_color.or_else(|| {
                        if t.placeholder_color.is_some() || t.hsla_placeholder_color.is_some() {
                            None
                        } else {
                            t.text_style.hsl_color.map(
                                |[hue_degrees, saturation, lightness, alpha]| {
                                    aqua_core::HslTextColor {
                                        hue_degrees,
                                        saturation,
                                        lightness,
                                        alpha,
                                    }
                                },
                            )
                        }
                    })
                } else {
                    t.text_style
                        .hsl_color
                        .map(|[hue_degrees, saturation, lightness, alpha]| {
                            aqua_core::HslTextColor {
                                hue_degrees,
                                saturation,
                                lightness,
                                alpha,
                            }
                        })
                };
                if let Some(color) = raw_color {
                    out.push((id, DisplayItem::PushHslTextColor(color)));
                }
                if let Some(color) = source_color {
                    out.push((id, DisplayItem::PushSourceHslTextColor(color)));
                }
                if !t.is_placeholder() && !t.text_opacity.is_empty() {
                    out.push((id, DisplayItem::PushTextOpacity(t.text_opacity.clone())));
                }
                out.push((
                    id,
                    DisplayItem::Text {
                        at: {
                            let padding = self
                                .padding(id)
                                .expect("invariant: a painted text node has a laid-out record");
                            [rect.x + padding.left, rect.y + padding.top]
                        },
                        gradient: paint.text_gradient.map(|gradient| (gradient, rect)),
                        run: TextRun {
                            id: self.run_id_for(id),
                            revision: t.revision(),
                        },
                        color: t.color,
                        opacity: 1.0,
                    },
                ));
                if !t.is_placeholder() && !t.text_opacity.is_empty() {
                    out.push((id, DisplayItem::PopTextOpacity));
                }
                if source_color.is_some() {
                    out.push((id, DisplayItem::PopSourceHslTextColor));
                }
                if raw_color.is_some() {
                    out.push((id, DisplayItem::PopHslTextColor));
                }
            }
            NodeKind::Media(m) => {
                if let Some(image) = &m.image {
                    let nonuniform = self.encoded_paint
                        || corners.top_left != corners.top_right
                        || corners.top_left != corners.bottom_right
                        || corners.top_left != corners.bottom_left;
                    if nonuniform {
                        out.push((
                            id,
                            DisplayItem::PushRoundedClip {
                                bounds: rect,
                                corners,
                            },
                        ));
                    }
                    out.push((
                        id,
                        DisplayItem::Image {
                            bounds: rect,
                            layer: media_layer(image.id()),
                            fit: m.fit,
                            position: m.position,
                            source: m.source,
                            opacity: m.opacity,
                            rounded_clip: if nonuniform { 0.0 } else { corners.top_left },
                        },
                    ));
                    if nonuniform {
                        out.push((id, DisplayItem::PopClip));
                    }
                }
            }
            NodeKind::Canvas(c) => {
                if let Some((pid, painter)) = c
                    .painter
                    .and_then(|pid| self.painters.get(&pid).map(|painter| (pid, painter)))
                {
                    let ops = match &painter.callback {
                        CanvasPainter::Legacy(paint) => {
                            paint(rect.translate(-scrolled.x, -scrolled.y))
                        }
                        CanvasPainter::ScrollStable(paint) => paint(rect),
                        CanvasPainter::Context(paint) => {
                            let corners = [
                                rect.origin(),
                                Point::new(rect.right(), rect.y),
                                Point::new(rect.x, rect.bottom()),
                                Point::new(rect.right(), rect.bottom()),
                            ]
                            .map(|point| world.apply(point));
                            let min_x = corners
                                .iter()
                                .map(|point| point.x)
                                .fold(f32::INFINITY, f32::min);
                            let max_x = corners
                                .iter()
                                .map(|point| point.x)
                                .fold(f32::NEG_INFINITY, f32::max);
                            let min_y = corners
                                .iter()
                                .map(|point| point.y)
                                .fold(f32::INFINITY, f32::min);
                            let max_y = corners
                                .iter()
                                .map(|point| point.y)
                                .fold(f32::NEG_INFINITY, f32::max);
                            let bounds = Rect::from_edges(min_x, min_y, max_x, max_y);
                            let viewport = Rect::from_origin_size(
                                Point::ZERO,
                                self.last_viewport.unwrap_or(Size::ZERO),
                            );
                            let clip =
                                child_clip.map_or(viewport, |active| viewport.intersect(active));
                            paint(CanvasPaintContext {
                                bounds,
                                clip,
                                node: id,
                                painter: pid,
                                token: painter.token.clone(),
                                deferred: &self.deferred_canvas_actions,
                            })
                        }
                    };
                    let scroll_canceled = scrolled != Point::ZERO
                        && !matches!(painter.callback, CanvasPainter::ScrollStable(_));
                    if scroll_canceled {
                        for active in self.scroll_active.borrow().iter() {
                            if let Some(slot) = self.scroll_state.borrow_mut().get_mut(active) {
                                slot.volatile = true;
                            }
                        }
                    }
                    let cancel = scroll_canceled && !ops.is_empty();
                    if cancel {
                        out.push((
                            id,
                            DisplayItem::PushTransform(Transform2D::translate(
                                scrolled.x, scrolled.y,
                            )),
                        ));
                    }
                    out.extend(ops.into_iter().map(|op| (id, op)));
                    if cancel {
                        out.push((id, DisplayItem::PopTransform));
                    }
                }
            }
            NodeKind::Viewport3D(v) => {
                if let Some(layer) = v.layer {
                    out.push((
                        id,
                        DisplayItem::External {
                            bounds: rect,
                            layer,
                            opacity: 1.0,
                            rounded_clip: 0.0,
                        },
                    ));
                }
            }
        }
        let child_scrolled = match scroll_offset {
            Some(scroll) => Point::new(scrolled.x + scroll.x, scrolled.y + scroll.y),
            None => scrolled,
        };
        if scroll_offset.is_some() {
            self.scroll_active.borrow_mut().push(id.raw());
        }
        let children = match include_children {
            true => rec.children.as_slice(),
            false => &[],
        };
        for &child in children {
            if !self.is_portal(child) {
                self.emit_node(
                    child,
                    child_scrolled,
                    child_clip,
                    child_cull,
                    child_world,
                    true,
                    out,
                );
            }
        }
        if scroll_offset.is_some() {
            self.scroll_active.borrow_mut().pop();
            out.push((id, DisplayItem::PopTransform));
        }
        if clips {
            out.push((id, DisplayItem::PopClip));
        }
        if shaped {
            if let Some(border) = paint.hsla_border {
                out.push((
                    id,
                    DisplayItem::HslaBorder {
                        bounds: rect,
                        corners,
                        widths: border.widths,
                        color: border.color,
                        dashed: border.dashed,
                    },
                ));
            }
            if let Some(border) = paint.border {
                out.push((
                    id,
                    DisplayItem::Quad {
                        bounds: rect,
                        corners,
                        fill: Oklch::TRANSPARENT,
                        border_widths: paint
                            .border_widths
                            .unwrap_or_else(|| aqua_core::Insets::uniform(border.width)),
                        border_color: border.color,
                        dashed: paint.border_dashed,
                    },
                ));
            }
        } else if !paint.shadows.is_empty()
            && let Some(border) = paint.border
        {
            out.push((
                id,
                DisplayItem::Rect {
                    bounds: rect,
                    radius: paint.corners.map_or(own_radius, |r| r.top_left),
                    fill: Oklch::TRANSPARENT,
                    border_width: border.width,
                    border_color: border.color,
                    shadow: None,
                },
            ));
        }
        if self.focused == Some(id)
            && !self.is_disabled(id)
            && self.link_focus().is_none_or(|(node, _)| node != id)
        {
            let emit_ring = |out: &mut Vec<(NodeId, DisplayItem)>,
                             bounds: Rect,
                             ring_corners: aqua_core::CornerRadii,
                             ring_radius: f32,
                             ring: crate::style::Border| {
                out.push((
                    id,
                    if self.encoded_paint {
                        DisplayItem::Quad {
                            bounds,
                            corners: ring_corners,
                            fill: Oklch::TRANSPARENT,
                            border_widths: aqua_core::Insets::uniform(ring.width),
                            border_color: ring.color,
                            dashed: false,
                        }
                    } else {
                        DisplayItem::Rect {
                            bounds,
                            radius: ring_radius,
                            fill: Oklch::TRANSPARENT,
                            border_width: ring.width,
                            border_color: ring.color,
                            shadow: None,
                        }
                    },
                ));
            };
            match paint.focus_ring {
                crate::style::FocusRing::Custom(ring) if self.is_focus_visible(id) => {
                    emit_ring(out, rect, corners, own_radius, ring);
                }
                crate::style::FocusRing::Auto if rec.focusable && self.is_focus_visible(id) => {
                    let ring = self.control_theme.focus_ring();
                    let (bounds, radius, corners) = if self
                        .control_skins
                        .get(&id)
                        .is_some_and(|skin| skin.is_checkbox())
                        && let Some(indicator) =
                            rec.children.first().and_then(|child| self.get(*child))
                        && let Some(bounds) = indicator.bounds
                    {
                        let radius = indicator.paint().radius.resolve(bounds.size());
                        (bounds, radius, aqua_core::CornerRadii::uniform(radius))
                    } else {
                        (rect, own_radius, corners)
                    };
                    let expand = |radius: f32| radius + ring.width;
                    let outer = aqua_core::CornerRadii {
                        top_left: expand(corners.top_left),
                        top_right: expand(corners.top_right),
                        bottom_left: expand(corners.bottom_left),
                        bottom_right: expand(corners.bottom_right),
                    };
                    emit_ring(out, bounds.inflate(ring.width), outer, expand(radius), ring);
                }
                crate::style::FocusRing::Auto
                | crate::style::FocusRing::Custom(_)
                | crate::style::FocusRing::None => {}
            }
        }
        if group_opacity.is_some() {
            out.push((id, DisplayItem::PopOpacity));
        }
        if paint.text_color_map.is_some() {
            out.push((id, DisplayItem::PopTextColorMap));
        }
        if own_shimmer.is_some() {
            out.push((id, DisplayItem::PopHslTextColorMap));
        }
        if paint.hsl_text_shimmer.is_some() {
            out.push((id, DisplayItem::PopHslTextColorMap));
        }
        if paint.hsl_text_color_map.is_some() {
            out.push((id, DisplayItem::PopHslTextColorMap));
        }
        if paint.content_blur.is_some() {
            out.push((id, DisplayItem::PopContentBlur));
        }
        if paint.quad_pulse.is_some() {
            out.push((id, DisplayItem::PopQuadPulse));
        }
        if transform.is_some() {
            out.push((id, DisplayItem::PopTransform));
        }
    }

    fn run_id_for(&self, id: NodeId) -> u64 {
        // Stable per node: index + generation folded into one u64.
        // NOTE: interim scheme until the text RunRegistry mints runs; the
        // revision contract (bump on every content change) already holds.
        ((id.raw().index as u64) << 32) | id.raw().generation as u64
    }

    fn structure_changed(&mut self) {
        self.children_changed();
        self.key_index.get_mut().take();
    }

    fn children_changed(&mut self) {
        self.last_hit.take();
        self.invalidate_fill_changes();
        self.structure_epoch += 1;
    }

    pub fn structure_epoch(&self) -> u64 {
        self.structure_epoch
    }

    fn with_key_slot<R>(&self, key: KeyHash, read: impl FnOnce(Option<&KeySlot>) -> R) -> R {
        let mut index = self.key_index.borrow_mut();
        let map = index.get_or_insert_with(|| {
            let ids = self.traverse();
            let mut map: HashMap<KeyHash, KeySlot> = HashMap::with_capacity(ids.len() / 4);
            for id in ids {
                if let Some(key) = self.nodes.get(id.raw()).and_then(|record| record.key) {
                    match map.entry(key) {
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            entry.insert(KeySlot::One(id));
                        }
                        std::collections::hash_map::Entry::Occupied(mut entry) => {
                            entry.get_mut().push(id);
                        }
                    }
                }
            }
            map
        });
        if let Some(slot) = map.get_mut(&key)
            && let KeySlot::Unordered(ids) = slot
        {
            let mut ids = std::mem::take(ids);
            ids.sort_by_cached_key(|id| self.paint_path(*id));
            *slot = KeySlot::Many(ids);
        }
        read(map.get(&key))
    }

    fn paint_path(&self, id: NodeId) -> Vec<usize> {
        let mut path = Vec::new();
        let mut child = id;
        while let Some(parent) = self.get(child).and_then(|record| record.parent) {
            path.extend(
                self.get(parent).and_then(|record| {
                    record.children.iter().position(|sibling| *sibling == child)
                }),
            );
            child = parent;
        }
        path.reverse();
        path
    }

    fn keyed_nodes(&self, root: NodeId) -> Vec<(KeyHash, NodeId)> {
        let mut keyed = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if let Some(record) = self.get(id) {
                keyed.extend(record.key.map(|key| (key, id)));
                stack.extend(record.children.iter().copied());
            }
        }
        keyed
    }

    fn index_mounted(&mut self, root: NodeId) {
        if self.key_index.get_mut().is_none() {
            return;
        }
        let keyed = self.keyed_nodes(root);
        if let Some(index) = self.key_index.get_mut() {
            for (key, id) in keyed {
                match index.entry(key) {
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(KeySlot::One(id));
                    }
                    std::collections::hash_map::Entry::Occupied(mut entry) => {
                        entry.get_mut().mount(id);
                    }
                }
            }
        }
    }

    fn unindex_unmounted(&mut self, root: NodeId) {
        if self.key_index.get_mut().is_none() {
            return;
        }
        let keyed = self.keyed_nodes(root);
        if let Some(index) = self.key_index.get_mut() {
            for (key, id) in keyed {
                if index.get_mut(&key).is_some_and(|slot| slot.unmount(id)) {
                    index.remove(&key);
                }
            }
        }
    }

    pub fn nodes_with_key(&self, key: KeyHash) -> Vec<NodeId> {
        self.with_key_slot(key, |slot| slot.map_or_else(Vec::new, KeySlot::to_vec))
    }

    pub fn last_node_with_key(&self, key: KeyHash) -> Option<NodeId> {
        self.with_key_slot(key, |slot| slot.map(KeySlot::last))
    }

    pub fn sole_node_with_key(&self, key: KeyHash) -> Option<NodeId> {
        self.with_key_slot(key, |slot| match slot {
            Some(KeySlot::One(id)) => Some(*id),
            _ => None,
        })
    }

    pub fn find_by_key(&self, key: KeyHash) -> Option<NodeId> {
        self.with_key_slot(key, |slot| slot.map(KeySlot::first))
    }

    /// Depth-first traversal in paint order (for focus order, debugging).
    pub fn traverse(&self) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = self.root.map_or(Vec::new(), |r| vec![r]);
        while let Some(id) = stack.pop() {
            out.push(id);
            if let Some(rec) = self.nodes.get(id.raw()) {
                stack.extend(rec.children.iter().rev().copied());
            }
        }
        self.visited.set(self.visited.get() + out.len());
        out
    }
}

fn leaf_measure<'a>(
    measurer: &'a dyn TextMeasurer,
    scale: Option<f32>,
    measured: &'a mut usize,
) -> impl FnMut(
    LayoutInput,
    taffy::NodeId,
    Option<&mut LeafCtx>,
    &taffy::Style,
) -> taffy::tree::LayoutOutput
       + 'a {
    let epoch = measurer.memo_epoch();
    move |input, _, mut ctx, style| {
        use taffy::util::ResolveOrZero as _;
        *measured += 1;
        aqua_core::checkpoint::reach();
        let mut content_baseline = None;
        let mut output = taffy::compute_leaf_layout(
            input,
            style,
            |_, _| 0.0,
            |known, available| {
                let measured = match scale {
                    Some(scale) => measure_leaf_encoded(
                        known,
                        available,
                        ctx.as_deref_mut(),
                        measurer,
                        scale,
                        epoch,
                    ),
                    None => measure_leaf(known, available, ctx.as_deref_mut(), measurer, epoch),
                };
                content_baseline = measured.first_baseline;
                measured.size
            },
        );
        let content_baseline = content_baseline.or_else(|| {
            let inset = |edge: taffy::style::LengthPercentage| {
                edge.resolve_or_zero(input.parent_size.width, |_, _| 0.0)
            };
            let width = output.size.width
                - inset(style.padding.left)
                - inset(style.padding.right)
                - inset(style.border.left)
                - inset(style.border.right);
            let known = taffy::geometry::Size {
                width: Some(width.max(0.0)),
                height: None,
            };
            let available = taffy::geometry::Size {
                width: AvailableSpace::Definite(width.max(0.0)),
                height: AvailableSpace::MaxContent,
            };
            match scale {
                Some(scale) => measure_leaf_encoded(
                    known,
                    available,
                    ctx.as_deref_mut(),
                    measurer,
                    scale,
                    epoch,
                ),
                None => measure_leaf(known, available, ctx.as_deref_mut(), measurer, epoch),
            }
            .first_baseline
        });
        if let Some(baseline) = content_baseline {
            let top = style
                .padding
                .top
                .resolve_or_zero(input.parent_size.width, |_, _| 0.0)
                + style
                    .border
                    .top
                    .resolve_or_zero(input.parent_size.width, |_, _| 0.0);
            output.baselines = taffy::tree::Baselines::from_first(Some(top + baseline));
        }
        output
    }
}

struct LeafMeasurement {
    size: taffy::geometry::Size<f32>,
    first_baseline: Option<f32>,
}

fn measure_leaf_encoded(
    known_dimensions: taffy::geometry::Size<Option<f32>>,
    available_space: taffy::geometry::Size<AvailableSpace>,
    ctx: Option<&mut LeafCtx>,
    measurer: &dyn TextMeasurer,
    scale: f32,
    epoch: Option<u64>,
) -> LeafMeasurement {
    let available = |value| match value {
        AvailableSpace::Definite(value) => AvailableSpace::Definite(value / scale),
        other => other,
    };
    let logical = measure_leaf(
        taffy::geometry::Size {
            width: known_dimensions.width.map(|value| value / scale),
            height: known_dimensions.height.map(|value| value / scale),
        },
        taffy::geometry::Size {
            width: available(available_space.width),
            height: available(available_space.height),
        },
        ctx,
        measurer,
        epoch,
    );
    let device = crate::layout::editor::snap_measured_size_to_device_pixels(
        Size::new(logical.size.width, logical.size.height),
        scale,
    );
    LeafMeasurement {
        size: taffy::geometry::Size {
            width: device.w,
            height: device.h,
        },
        first_baseline: logical.first_baseline.map(|baseline| baseline * scale),
    }
}

fn measure_leaf(
    known_dimensions: taffy::geometry::Size<Option<f32>>,
    available_space: taffy::geometry::Size<AvailableSpace>,
    ctx: Option<&mut LeafCtx>,
    measurer: &dyn TextMeasurer,
    epoch: Option<u64>,
) -> LeafMeasurement {
    let mut size = taffy::geometry::Size {
        width: known_dimensions.width.unwrap_or(0.0),
        height: known_dimensions.height.unwrap_or(0.0),
    };
    let Some(LeafCtx { text: Some(leaf) }) = ctx else {
        return LeafMeasurement {
            size,
            first_baseline: None,
        };
    };
    let LeafText {
        text,
        font_size: _,
        text_style,
        spans,
        multiline,
        memo,
    } = leaf.as_mut();
    let max_width = if *multiline {
        match available_space.width {
            AvailableSpace::Definite(w) => Some(w),
            AvailableSpace::MinContent => Some(0.0),
            AvailableSpace::MaxContent => None,
        }
    } else {
        None
    };
    let max_width_bits = max_width.map_or(u32::MAX, f32::to_bits);
    let remembered = epoch.and_then(|epoch| {
        (*memo).filter(|memo| memo.epoch == epoch && memo.max_width_bits == max_width_bits)
    });
    let measured = match remembered {
        Some(memo) => memo.measured,
        None => {
            let measured =
                measurer.measure_with_baseline(text, text_style, spans, max_width, *multiline);
            if let Some(epoch) = epoch {
                *memo = Some(MeasureMemo {
                    epoch,
                    max_width_bits,
                    measured,
                });
            }
            measured
        }
    };
    if known_dimensions.width.is_none() {
        size.width = measured.size.w;
    }
    if known_dimensions.height.is_none() {
        size.height = measured.size.h;
    }
    LeafMeasurement {
        size,
        first_baseline: Some(measured.first_baseline),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::NaiveMeasurer;
    use crate::style::{Axis, LayoutStyle, Length};

    #[test]
    fn every_primitive_paints_without_wrapper_nodes() {
        let kinds = [
            NodeKind::text(TextContent::label("painted")),
            NodeKind::Media(MediaContent::default()),
            NodeKind::Scroll(ScrollContent::default()),
            NodeKind::Canvas(CanvasContent::default()),
            NodeKind::Viewport3D(ViewportContent::default()),
        ];
        for kind in kinds {
            let mut tree = UiTree::new();
            let mut spec = NodeSpec::new(
                kind,
                LayoutStyle {
                    width: crate::style::Extent::Length(Length::Px(100.0)),
                    height: crate::style::Extent::Length(Length::Px(40.0)),
                    ..Default::default()
                },
            );
            spec.paint = Paint {
                // A border must draw even when there is no background fill.
                border: Some(crate::style::Border {
                    width: 2.0,
                    color: Oklch::WHITE,
                }),
                opacity: Some(0.5),
                clip: true,
                radius: crate::style::Radius::Px(6.0),
                ..Default::default()
            };
            let id = tree.mount_spec(spec);
            tree.compute_layout(Size::new(100.0, 40.0), &NaiveMeasurer)
                .unwrap();
            let ops: Vec<_> = tree.emit_scene().into_iter().map(|(_, op)| op).collect();
            assert_eq!(tree.traverse(), vec![id]);
            assert!(matches!(ops.first(), Some(DisplayItem::PushOpacity(o)) if *o == 0.5));
            assert!(
                matches!(&ops[1], DisplayItem::Rect { fill, border_width, .. }
                if *fill == Oklch::TRANSPARENT && *border_width == 2.0)
            );
            assert!(matches!(&ops[2], DisplayItem::PushClip { radius, .. } if *radius == 6.0));
            assert!(matches!(&ops[ops.len() - 2], DisplayItem::PopClip));
            assert!(matches!(ops.last(), Some(DisplayItem::PopOpacity)));
        }
    }

    #[test]
    fn keyed_paint_update_preserves_editor_and_avoids_layout_invalidation() {
        let mut tree = UiTree::new();
        let field = || {
            NodeSpec::new(
                NodeKind::text(TextContent::editable("draft", false)),
                LayoutStyle {
                    width: crate::style::Extent::Length(Length::Px(100.0)),
                    height: crate::style::Extent::Length(Length::Px(40.0)),
                    ..Default::default()
                },
            )
            .keyed(1u64)
        };
        let root = tree.mount_spec(column(vec![field()]));
        let id = tree.get(root).unwrap().children[0];
        tree.compute_layout(Size::new(200.0, 200.0), &NaiveMeasurer)
            .unwrap();
        let paint = Paint {
            fill: Some(Oklch::WHITE),
            ..Default::default()
        };
        let version = tree.content_version();
        assert!(tree.set_paint(id, paint.clone()));
        assert!(!tree.get(id).unwrap().dirty_layout);
        assert!(tree.content_version() > version);
        let version = tree.content_version();
        assert!(!tree.set_paint(id, paint.clone()));
        assert_eq!(tree.content_version(), version);
        let mut updated = field();
        updated.paint = Paint {
            fill: Some(Oklch::BLACK),
            ..Default::default()
        };
        tree.sync_children(root, vec![updated]);
        assert_eq!(tree.get(root).unwrap().children, vec![id]);
        assert_eq!(tree.paint(id).unwrap().fill, Some(Oklch::BLACK));
        assert_eq!(tree.get(id).map(text_of).as_deref(), Some("draft"));
    }

    #[test]
    fn keyed_static_label_restyles_without_text_change() {
        let mut tree = UiTree::new();
        let spec = || {
            NodeSpec::new(
                NodeKind::text(TextContent::label("same")),
                LayoutStyle::default(),
            )
            .keyed(1u64)
        };
        let root = tree.mount_spec(column(vec![spec()]));
        let id = tree.get(root).unwrap().children[0];
        let mut next = spec();
        if let NodeKind::Text(ref mut tc) = next.kind {
            tc.color = Oklch::BLACK;
            tc.font_size = 24.0;
            tc.wrap = true;
        }
        tree.sync_children(root, vec![next]);
        assert_eq!(tree.get(root).unwrap().children, vec![id]);
        let NodeKind::Text(tc) = &tree.get(id).unwrap().kind else {
            panic!("text expected")
        };
        assert_eq!(tc.text(), "same");
        assert_eq!(tc.color, Oklch::BLACK);
        assert_eq!(tc.font_size, 24.0);
        assert!(tc.wrap);
    }

    fn spec_box(key: u64, label: &str) -> NodeSpec {
        NodeSpec::new(NodeKind::Box(BoxContent::default()), LayoutStyle::default())
            .keyed(key)
            .child(NodeSpec::new(
                NodeKind::text(TextContent::label(label)),
                LayoutStyle::default(),
            ))
    }

    fn column(children: Vec<NodeSpec>) -> NodeSpec {
        let style = LayoutStyle {
            axis: Axis::Column,
            width: crate::style::Extent::Length(Length::Px(200.0)),
            height: crate::style::Extent::Length(Length::Px(200.0)),
            ..Default::default()
        };
        let mut root = NodeSpec::new(NodeKind::Box(BoxContent::default()), style);
        root.children = children;
        root
    }

    fn box_tree() -> (UiTree, NodeId, NodeId) {
        let mut tree = UiTree::new();
        let root_style = LayoutStyle {
            axis: Axis::Column,
            width: crate::style::Extent::Length(Length::Px(200.0)),
            height: crate::style::Extent::Length(Length::Px(200.0)),
            ..Default::default()
        };
        let root = tree.insert(None, NodeKind::Box(BoxContent::default()), root_style);
        let child_style = LayoutStyle {
            width: crate::style::Extent::Length(Length::Px(50.0)),
            height: crate::style::Extent::Length(Length::Px(30.0)),
            ..Default::default()
        };
        let child = tree.insert(
            Some(root),
            NodeKind::Box(BoxContent::default()),
            child_style,
        );
        (tree, root, child)
    }

    #[test]
    fn flex_column_layout_commits_rects() {
        let (mut tree, _root, child) = box_tree();
        tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
            .unwrap();
        let r = tree.rect(child).unwrap();
        assert_eq!((r.x, r.y, r.w, r.h), (0.0, 0.0, 50.0, 30.0));
    }

    #[test]
    fn set_text_invalidates_and_remeasures() {
        let mut tree = UiTree::new();
        let root = tree.insert(
            None,
            NodeKind::Box(BoxContent::default()),
            LayoutStyle::default(),
        );
        let text = tree.insert(
            Some(root),
            NodeKind::text(TextContent::label("hi")),
            LayoutStyle::default(),
        );
        tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
            .unwrap();
        let before = tree.rect(text).unwrap();
        assert!(tree.set_text(text, "a much longer line of text"));
        tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
            .unwrap();
        let after = tree.rect(text).unwrap();
        assert!(after.w > before.w, "{before:?} -> {after:?}");
    }

    #[test]
    fn editing_uses_editor_grapheme_safe() {
        let mut tc = TextContent::editable("a🇺🇸b", false);
        assert!(tc.is_editable());
        // Move to end, delete one grapheme: the whole flag goes, not half.
        tc.move_caret(false, false);
        tc.move_caret(false, false);
        tc.move_caret(false, false);
        assert!(tc.delete_backward());
        assert_eq!(tc.text(), "a🇺🇸");
        // Static labels allocate no editor and reject edits.
        let mut label = TextContent::label("hi");
        assert!(!label.is_editable());
        assert!(!label.insert_at_caret("x"));
        assert_eq!(label.text(), "hi");
    }

    #[test]
    fn placeholder_shows_only_when_empty_hides_on_type_restores_on_clear() {
        let mut tc = TextContent::editable("", false);
        tc.placeholder = "Search...".to_string();
        assert!(tc.is_placeholder());
        assert_eq!(tc.display_text(), "Search...");
        assert_eq!(tc.text(), "");
        assert_eq!(tc.caret(), Some(0));
        // Typing hides it; the model holds only real input, no fake content.
        tc.insert_at_caret("a");
        assert!(!tc.is_placeholder());
        assert_eq!(tc.display_text(), "a");
        assert_eq!(tc.text(), "a");
        // Clearing restores it.
        tc.delete_backward();
        assert_eq!(tc.text(), "");
        assert!(tc.is_placeholder());
        assert_eq!(tc.display_text(), "Search...");
    }

    #[test]
    fn placeholder_yields_to_ime_preedit_and_ignores_static() {
        let mut tc = TextContent::editable("", false);
        tc.placeholder = "Search...".to_string();
        // Preedit takes precedence while composing; nothing commits.
        if let TextBacking::Editable(ref mut ed) = tc.backing {
            ed.set_composition("に", 0..3);
        }
        assert!(!tc.is_placeholder());
        assert_eq!(tc.display_text(), "に");
        assert_eq!(tc.text(), "");
        if let TextBacking::Editable(ref mut ed) = tc.backing {
            ed.cancel_composition();
        }
        assert!(tc.is_placeholder());
        // Static labels ignore the field entirely.
        let mut label = TextContent::label("");
        label.placeholder = "ignored".to_string();
        assert!(!label.is_placeholder());
        assert_eq!(label.display_text(), "");
    }

    #[test]
    fn caret_and_revision_tracks_edits() {
        let mut tc = TextContent::editable("hello", false);
        let r0 = tc.revision();
        // Caret starts at 0; move to end, then insert appends.
        tc.move_caret(false, false);
        tc.move_caret(false, false);
        tc.move_caret(false, false);
        tc.move_caret(false, false);
        tc.move_caret(false, false);
        assert!(tc.insert_at_caret("!"));
        assert!(tc.revision() > r0);
        assert_eq!(tc.caret(), Some(6));
        assert_eq!(tc.text(), "hello!");
    }

    #[test]
    fn remove_drops_subtree_and_stale_handles_fail() {
        let (mut tree, root, child) = box_tree();
        assert!(tree.remove(child));
        assert!(tree.get(child).is_none());
        assert_eq!(tree.get(root).unwrap().children.len(), 0);
        assert!(!tree.remove(child));
    }

    #[test]
    fn scroll_emits_clip_ops() {
        let mut tree = UiTree::new();
        let rs = LayoutStyle {
            width: crate::style::Extent::Length(Length::Px(100.0)),
            height: crate::style::Extent::Length(Length::Px(100.0)),
            ..Default::default()
        };
        let root = tree.insert(
            None,
            NodeKind::Scroll(ScrollContent {
                offset: Point::new(0.0, 0.0),
            }),
            rs,
        );
        let cs = LayoutStyle {
            width: crate::style::Extent::Length(Length::Px(100.0)),
            height: crate::style::Extent::Length(Length::Px(400.0)),
            ..Default::default()
        };
        tree.insert(Some(root), NodeKind::Box(BoxContent::default()), cs);
        tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
            .unwrap();
        let ops: Vec<_> = tree.emit_scene().into_iter().map(|(_, op)| op).collect();
        assert!(matches!(ops[0], DisplayItem::PushClip { .. }));
        assert!(matches!(ops[ops.len() - 1], DisplayItem::PopClip));
    }

    #[test]
    fn scroll_clamps_to_content() {
        let mut tree = UiTree::new();
        let rs = LayoutStyle {
            width: crate::style::Extent::Length(Length::Px(100.0)),
            height: crate::style::Extent::Length(Length::Px(100.0)),
            ..Default::default()
        };
        let root = tree.insert(
            None,
            NodeKind::Scroll(ScrollContent {
                offset: Point::ZERO,
            }),
            rs,
        );
        let cs = LayoutStyle {
            width: crate::style::Extent::Length(Length::Px(100.0)),
            height: crate::style::Extent::Length(Length::Px(400.0)),
            ..Default::default()
        };
        tree.insert(Some(root), NodeKind::Box(BoxContent::default()), cs);
        tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
            .unwrap();
        assert!(tree.scroll_to(root, Point::new(0.0, 10_000.0)));
        let off = match tree.get(root).unwrap().kind {
            NodeKind::Scroll(s) => s.offset,
            _ => unreachable!(),
        };
        assert_eq!(off.y, 300.0);
    }

    #[test]
    fn keyed_reorder_preserves_identity() {
        let mut tree = UiTree::new();
        let root = tree.mount_spec(column(vec![
            spec_box(1, "row one"),
            spec_box(2, "row two"),
            spec_box(3, "row three"),
        ]));
        tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
            .unwrap();
        let before: Vec<NodeId> = tree.get(root).unwrap().children.clone();
        assert_eq!(before.len(), 3);
        // Reverse the rows by key. Nodes must be reused, not rebuilt.
        let after = tree.sync_children(
            root,
            vec![
                spec_box(3, "row three"),
                spec_box(1, "row one"),
                spec_box(2, "row two"),
            ],
        );
        assert_eq!(after, vec![before[2], before[0], before[1]]);
        assert_eq!(tree.len(), 7); // root + 3 rows + 3 texts, nothing leaked
    }

    #[test]
    fn focus_and_caret_survive_keyed_reorder() {
        let mut tree = UiTree::new();
        let root = tree.mount_spec(column(vec![
            NodeSpec::new(
                NodeKind::text(TextContent::editable("first", false)),
                LayoutStyle::default(),
            )
            .keyed("a"),
            NodeSpec::new(
                NodeKind::text(TextContent::editable("second", false)),
                LayoutStyle::default(),
            )
            .keyed("b"),
        ]));
        tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
            .unwrap();
        let ids: Vec<NodeId> = tree.get(root).unwrap().children.clone();
        // Focus the second row and type into it.
        assert!(tree.set_focused(Some(ids[1])));
        tree.set_text(ids[1], "second!");
        // Reorder: focus and content must follow the key, not the position.
        let after = tree.sync_children(
            root,
            vec![
                NodeSpec::new(
                    NodeKind::text(TextContent::editable("", false)),
                    LayoutStyle::default(),
                )
                .keyed("b"),
                NodeSpec::new(
                    NodeKind::text(TextContent::editable("", false)),
                    LayoutStyle::default(),
                )
                .keyed("a"),
            ],
        );
        assert_eq!(after, vec![ids[1], ids[0]]);
        assert_eq!(tree.focused(), Some(ids[1]));
        // Content was updated in place to the synced descriptor's text...
        // (sync carries the new props; identity is what survives).
        assert!(tree.get(ids[1]).is_some());
    }

    #[test]
    fn kind_change_replaces_node() {
        let mut tree = UiTree::new();
        let root = tree.mount_spec(column(vec![NodeSpec::new(
            NodeKind::text(TextContent::label("x")),
            LayoutStyle::default(),
        )
        .keyed("k")]));
        let before: Vec<NodeId> = tree.get(root).unwrap().children.clone();
        let after = tree.sync_children(
            root,
            vec![
                NodeSpec::new(NodeKind::Box(BoxContent::default()), LayoutStyle::default())
                    .keyed("k"),
            ],
        );
        assert_ne!(after[0], before[0]);
        assert!(tree.get(before[0]).is_none());
    }

    #[test]
    fn commands_drain_before_layout_in_order() {
        let mut tree = UiTree::new();
        let root = tree.insert(
            None,
            NodeKind::Box(BoxContent::default()),
            LayoutStyle::default(),
        );
        let text = tree.insert(
            Some(root),
            NodeKind::text(TextContent::label("a")),
            LayoutStyle::default(),
        );
        tree.push_command(UiCommand::SetText {
            node: text,
            text: "hello".into(),
        });
        tree.push_command(UiCommand::SetText {
            node: text,
            text: "hello world".into(),
        });
        assert_eq!(tree.pending_commands(), 2);
        tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
            .unwrap();
        assert_eq!(tree.pending_commands(), 0);
        assert_eq!(tree.get(text).map(text_of).as_deref(), Some("hello world"));
    }

    #[test]
    fn canvas_painter_splices_ops() {
        let mut tree = UiTree::new();
        let root = tree.insert(
            None,
            NodeKind::Box(BoxContent::default()),
            LayoutStyle::default(),
        );
        let canvas = tree.insert(
            Some(root),
            NodeKind::Canvas(CanvasContent { painter: None }),
            LayoutStyle::default(),
        );
        tree.set_canvas_painter(
            canvas,
            Box::new(|bounds| {
                vec![DisplayItem::BackdropBlur {
                    bounds,
                    radius: 8.0,
                }]
            }),
        );
        tree.compute_layout(Size::new(100.0, 100.0), &NaiveMeasurer)
            .unwrap();
        let ops = tree.emit_scene();
        assert!(ops
            .iter()
            .any(|(_, op)| matches!(op, DisplayItem::BackdropBlur { .. })));
    }

    #[test]
    fn action_callbacks_fire_without_tree_access() {
        use std::sync::{Arc, Mutex};
        let mut tree = UiTree::new();
        let root = tree.insert(
            None,
            NodeKind::Box(BoxContent::default()),
            LayoutStyle::default(),
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        tree.set_action_callback(
            root,
            ActionKind::Activate,
            Box::new(move |e| {
                seen2.lock().unwrap().push(e.node);
            }),
        );
        tree.fire_action(ActionEvent {
            source: None,
            node: root,
            kind: ActionKind::Activate,
            text: None,
            focused: None,
            request: None,
        });
        assert_eq!(*seen.lock().unwrap(), vec![root]);
    }

    fn text_of(r: &NodeRecord) -> String {
        match &r.kind {
            NodeKind::Text(t) => t.text().to_string(),
            _ => String::new(),
        }
    }

    fn wide_tree(n: usize) -> (UiTree, NodeId, Vec<NodeId>) {
        let mut tree = UiTree::new();
        let root = tree.mount_spec(column((0..n).map(|i| spec_box(i as u64, "leaf")).collect()));
        tree.compute_layout(Size::new(2000.0, 2000.0), &NaiveMeasurer)
            .unwrap();
        let kids = tree.get(root).unwrap().children.clone();
        (tree, root, kids)
    }

    #[test]
    fn insert_spec_into_empty_and_nonempty_parents() {
        let mut tree = UiTree::new();
        // Empty parent: root with no children.
        let root = tree.mount_spec(column(vec![]));
        tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
            .unwrap();
        // Insert a keyed Canvas at index 0 of the empty parent: the fresh
        // detached node must never hit a taffy remove without a parent.
        let canvas = tree
            .insert_spec(
                root,
                0,
                NodeSpec::new(
                    NodeKind::Canvas(CanvasContent { painter: None }),
                    LayoutStyle::default(),
                )
                .keyed("c"),
            )
            .unwrap();
        // Index past the end clamps; keyed Text lands last.
        let text = tree
            .insert_spec(
                root,
                99,
                NodeSpec::new(
                    NodeKind::text(TextContent::label("hi")),
                    LayoutStyle::default(),
                )
                .keyed("t"),
            )
            .unwrap();
        // Insert at index 0 pushes the others back.
        let first = tree
            .insert_spec(
                root,
                0,
                NodeSpec::new(NodeKind::Box(BoxContent::default()), LayoutStyle::default())
                    .keyed("b"),
            )
            .unwrap();
        let kids = tree.get(root).unwrap().children.clone();
        assert_eq!(kids, vec![first, canvas, text]);
        // Layout runs cleanly; rects commit for every inserted node.
        tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
            .unwrap();
        assert!(tree.rect(first).is_some());
        assert!(tree.rect(canvas).is_some());
        assert!(tree.rect(text).is_some());
        assert_eq!(tree.len(), 4);
    }

    #[test]
    fn paint_only_change_skips_layout_at_scale() {
        for n in [10usize, 1000, 10000] {
            let (mut tree, _root, kids) = wide_tree(n);
            assert!(!tree.last_stats().layout_skipped);
            let rect_before = tree.rect(kids[n / 2]).unwrap();
            let v0 = tree.content_version();
            // Paint-only mutation: fill color through a paint path.
            {
                let rec = tree.get_mut(kids[0]).unwrap();
                if let NodeKind::Box(ref mut b) = rec.kind {
                    let mut paint = b.paint_ref().into_owned();
                    paint.fill = Some(Oklch::from_hex("#123456").unwrap());
                    b.set_paint(paint);
                }
            }
            assert!(tree.content_version() > v0);
            tree.compute_layout(Size::new(2000.0, 2000.0), &NaiveMeasurer)
                .unwrap();
            let stats = tree.last_stats();
            assert!(stats.layout_skipped, "n={n}");
            assert_eq!(stats.nodes_measured, 0, "n={n}");
            assert_eq!(stats.nodes_traversed, 0, "n={n}");
            // Committed rects are untouched by the skipped layout.
            assert_eq!(tree.rect(kids[n / 2]).unwrap(), rect_before);
            // ...but the paint delta lists exactly the touched node.
            let changed = tree.changed_paint(v0);
            assert_eq!(changed, vec![kids[0]]);
        }
    }

    #[test]
    fn viewport_change_forces_layout() {
        let (mut tree, _root, _kids) = wide_tree(100);
        tree.compute_layout(Size::new(2000.0, 2000.0), &NaiveMeasurer)
            .unwrap();
        assert!(tree.last_stats().layout_skipped);
        tree.compute_layout(Size::new(800.0, 600.0), &NaiveMeasurer)
            .unwrap();
        assert!(!tree.last_stats().layout_skipped);
    }

    #[test]
    fn emit_semantics_carries_roles_bounds_focus() {
        use aqua_core::{Role, SemanticNode};
        let mut tree = UiTree::new();
        let root = tree.mount_spec(column(vec![
            NodeSpec::new(
                NodeKind::text(TextContent::label("hello")),
                LayoutStyle::default(),
            )
            .keyed("t"),
            NodeSpec::new(NodeKind::Box(BoxContent::default()), LayoutStyle::default()).keyed("b"),
        ]));
        tree.compute_layout(Size::new(300.0, 300.0), &NaiveMeasurer)
            .unwrap();
        let kids = tree.get(root).unwrap().children.clone();
        assert!(tree.set_focusable(kids[1], true));
        tree.set_semantics(
            kids[1],
            NodeSemantics {
                role: Role::Button,
                label: "Add".to_string(),
                disabled: false,
                selected: false,
                value_text: None,
                collection: None,
                ..Default::default()
            },
        );
        assert!(tree.set_focused(Some(kids[1])));
        let nodes: Vec<SemanticNode> = tree.emit_semantics();
        assert_eq!(nodes.len(), 3);
        let button = nodes.iter().find(|n| n.node == kids[1]).unwrap();
        assert_eq!(button.role, Role::Button);
        assert_eq!(button.label, "Add");
        assert!(button.focused);
        assert!(button.bounds.is_some());
        assert_eq!(button.children.len(), 0);
        // Text label falls back to content; root lists both children.
        let text = nodes.iter().find(|n| n.node == kids[0]).unwrap();
        assert_eq!(text.label, "hello");
        let root_node = nodes.iter().find(|n| n.node == root).unwrap();
        assert_eq!(root_node.children, kids);
        assert!(!root_node.focused);
    }

    #[test]
    fn unknown_semantics_update_fails_closed() {
        use aqua_core::CollectionSemantics;
        let mut tree = UiTree::new();
        let bogus = NodeId::from_raw(RawId::INVALID);
        assert!(!tree.set_semantics(
            bogus,
            NodeSemantics {
                role: Role::Button,
                label: String::new(),
                disabled: false,
                selected: false,
                value_text: None,
                collection: Some(Box::new(CollectionSemantics {
                    set_size: Some(100),
                    position_in_set: Some(1),
                    ..Default::default()
                })),
                ..Default::default()
            }
        ));
    }

    #[test]
    fn collection_semantics_round_trip_through_emit() {
        use aqua_core::CollectionSemantics;
        let mut tree = UiTree::new();
        let root = tree.mount_spec(column(vec![spec_box(1, "row one")]));
        let row = tree.get(root).unwrap().children[0];
        assert!(tree.set_semantics(
            row,
            NodeSemantics {
                role: Role::ListItem,
                label: String::new(),
                disabled: false,
                selected: false,
                value_text: None,
                collection: Some(Box::new(CollectionSemantics {
                    set_size: Some(100),
                    position_in_set: Some(42),
                    ..Default::default()
                })),
                ..Default::default()
            }
        ));
        // Default is None (non-collection nodes report no coordinates).
        assert!(tree.get(root).unwrap().semantics.collection.is_none());
        let nodes = tree.emit_semantics();
        let sem = nodes.iter().find(|n| n.node == row).unwrap();
        assert_eq!(sem.role, Role::ListItem);
        assert_eq!(
            sem.collection,
            Some(CollectionSemantics {
                set_size: Some(100),
                position_in_set: Some(42),
                ..Default::default()
            })
        );
        let root_sem = nodes.iter().find(|n| n.node == root).unwrap();
        assert_eq!(root_sem.collection, None);
    }

    #[test]
    fn managed_container_skips_children_and_scroll() {
        use crate::style::Length;
        // Driver-owned containers: style/paint flow, children and scroll
        // stay with the driver even when the fresh spec disagrees.
        let mut tree = UiTree::new();
        let root = tree.mount_spec(column(vec![]));
        let body = tree
            .insert_spec(
                root,
                0,
                NodeSpec::new(
                    NodeKind::Scroll(ScrollContent {
                        offset: Point::new(0.0, 120.0),
                    }),
                    LayoutStyle {
                        width: crate::style::Extent::Length(Length::Px(200.0)),
                        height: crate::style::Extent::Length(Length::Px(200.0)),
                        ..Default::default()
                    },
                )
                .keyed("body"),
            )
            .unwrap();
        let row = tree
            .insert_spec(
                body,
                0,
                NodeSpec::new(
                    NodeKind::text(TextContent::label("row")),
                    LayoutStyle::default(),
                )
                .keyed("row-7"),
            )
            .unwrap();
        // Fresh managed spec: zero offset, no children, different paint.
        let mut fresh = NodeSpec::new(
            NodeKind::Scroll(ScrollContent {
                offset: Point::ZERO,
            }),
            LayoutStyle {
                width: crate::style::Extent::Length(Length::Px(200.0)),
                height: crate::style::Extent::Length(Length::Px(200.0)),
                ..Default::default()
            },
        );
        fresh.key = Some(hash_key("body"));
        fresh.paint = Paint {
            fill: Some(Oklch::BLACK),
            ..Default::default()
        };
        fresh.collection_managed = true;
        let ids = tree.sync_children(root, vec![fresh]);
        assert_eq!(ids, vec![body]);
        // Scroll offset preserved (not clobbered to zero).
        assert_eq!(tree.scroll_offset(body), Some(Point::new(0.0, 120.0)));
        // Realized children preserved (not replaced by the empty shell).
        assert_eq!(tree.get(body).unwrap().children, vec![row]);
        // Paint still flowed through.
        assert_eq!(tree.paint(body).unwrap().fill, Some(Oklch::BLACK));
    }

    #[test]
    fn large_keyed_reorder_preserves_identity() {
        // O(n) reconciliation (index map + draining iterator): reversing
        // 2000 keyed rows reuses every node instead of rebuilding.
        let n = 2000usize;
        let make = |rev: bool| {
            let mut idx: Vec<usize> = (0..n).collect();
            if rev {
                idx.reverse();
            }
            column(
                idx.into_iter()
                    .map(|i| spec_box(i as u64, "leaf"))
                    .collect(),
            )
        };
        let mut tree = UiTree::new();
        let root = tree.mount_spec(make(false));
        let before: Vec<NodeId> = tree.get(root).unwrap().children.clone();
        let after = tree.sync_children(root, make(true).children);
        assert_eq!(after.len(), n);
        for (i, id) in after.iter().enumerate() {
            assert_eq!(*id, before[n - 1 - i]);
        }
        assert_eq!(tree.len(), 2 * n + 1);
    }
    #[test]
    fn removing_row_with_focused_descendant_restores_live_parent() {
        let mut tree = UiTree::new();
        let root = tree.insert(
            None,
            NodeKind::Box(BoxContent::default()),
            LayoutStyle::default(),
        );
        let row = tree.insert(
            Some(root),
            NodeKind::Box(BoxContent::default()),
            LayoutStyle::default(),
        );
        let field = tree.insert(
            Some(row),
            NodeKind::text(TextContent::editable("draft", false)),
            LayoutStyle::default(),
        );
        tree.set_focusable(field, true);
        assert!(tree.set_focused(Some(field)));
        assert!(tree.remove(row));
        assert_eq!(tree.focused(), Some(root));
        assert!(tree.get(field).is_none());
    }
    #[test]
    fn synchronized_fresh_children_keep_parent_chain() {
        let mut tree = UiTree::new();
        let root = tree.insert(
            None,
            NodeKind::Box(BoxContent::default()),
            LayoutStyle::default(),
        );
        let child = NodeSpec::new(NodeKind::Box(BoxContent::default()), LayoutStyle::default())
            .child(NodeSpec::new(
                NodeKind::text(TextContent::label("nested")),
                LayoutStyle::default(),
            ));
        let ids = tree.sync_children(root, vec![child]);
        assert_eq!(tree.get(ids[0]).unwrap().parent, Some(root));
        let grandchild = tree.get(ids[0]).unwrap().children[0];
        assert_eq!(tree.get(grandchild).unwrap().parent, Some(ids[0]));
    }

    #[test]
    fn text_scale_doubles_effective_style_and_reflows_without_clipping_at_320px() {
        let mut tc = TextContent::label("Resize text test");
        tc.font_size = 16.0;
        let base = tc.effective_text_style_scaled(1.0);
        let doubled = tc.effective_text_style_scaled(2.0);
        assert_eq!(doubled.size_px, base.size_px * 2.0);
        assert!((doubled.line_height_px - base.line_height_px * 2.0).abs() < 1e-4);

        let mut tree = UiTree::new();
        let root = tree.insert(
            None,
            NodeKind::Box(BoxContent::default()),
            LayoutStyle {
                width: crate::style::Extent::Length(Length::Px(320.0)),
                ..Default::default()
            },
        );
        let mut label = TextContent::label(
            "This paragraph should wrap cleanly at 200 percent text scale inside 320px",
        );
        label.font_size = 16.0;
        label.wrap = true;
        let text_id = tree.insert(Some(root), NodeKind::text(label), LayoutStyle::default());

        tree.compute_layout(Size::new(320.0, 600.0), &NaiveMeasurer)
            .expect("100% layout succeeds");
        let r100 = tree.rect(text_id).expect("rect at 100%");

        assert!(tree.set_text_scale(2.0));
        assert!(!tree.set_text_scale(2.0)); // idempotent
        assert_eq!(tree.text_scale(), 2.0);

        tree.compute_layout(Size::new(320.0, 600.0), &NaiveMeasurer)
            .expect("200% layout succeeds");
        let r200 = tree.rect(text_id).expect("rect at 200%");
        assert!(
            r200.w <= 320.0 + 0.5,
            "width stays within 320px: {}",
            r200.w
        );
        assert!(
            r200.h > r100.h,
            "height grows when text doubles: {} -> {}",
            r100.h,
            r200.h
        );
    }
}
