use std::fmt;
use std::hash::Hash;
use std::rc::Rc;

use aqua_core::{Oklch, Point, Rect, ViewportId};
use aqua_reactive::Origin;
use aqua_text::document::SelectionBinding;
use aqua_text::{LineMode, Selection, StyledSpan, TextEditor, TextModel, TextStyle};

use super::{default_paint, hash_key, KeyHash};
use crate::style::{LayoutStyle, Paint};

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
        size: f32,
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
    pub(super) paint: crate::style::PaintValue,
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

    pub(super) fn set_srgba(&mut self, fill: aqua_core::Srgba8) -> bool {
        let changed = self.paint.set_srgba(fill);
        if changed {
            self.materialized.take();
        }
        changed
    }

    pub(super) fn set_fill(&mut self, fill: Option<Oklch>) -> bool {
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

pub(super) fn set_fill_slot(slot: &mut Option<Box<Paint>>, fill: Option<Oklch>) -> bool {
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
    pub origin: Origin,
    pub(crate) keys_read: u32,
    /// Children in paint order.
    pub children: Vec<NodeSpec>,
}

impl NodeSpec {
    /// Bare descriptor.
    #[track_caller]
    pub fn new(kind: NodeKind, style: LayoutStyle) -> Self {
        Self {
            origin: Origin::here(),
            keys_read: 0,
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
