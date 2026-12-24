use aqua_core::{NodeId, Oklch};
use aqua_reactive::{Origin, ReadSignal, WriteSignal};
use aqua_text::document::{SelectionBinding, SelectionDocumentId, SourceSlice};
use aqua_text::{Selection, StyledSpan, TextStyle};

use super::typography::layout_sugar;
use super::{Element, ElementBinding, ElementKind, NumberArg, Stylable, StyleArg, TypoChain};
use crate::style::{Axis, LayoutStyle, Length, Paint, Style, Typography};
use crate::theme::Part;
use crate::tree::{
    ActionKind, NodeKind, TextAppearance, TextBacking, TextContent, TextInlineGlyph, UiTree,
};

/// A value a text node can display: a literal (plain data) or an explicit
/// [`ReadSignal`] (declares the dynamic input; the mount step snapshots the
/// initial text and subscribes the update effect — no hidden tracking).
pub trait TextSource {
    /// Resolve into initial text, pushing a subscription binding when dynamic.
    fn apply_to(self, initial: &mut String, bindings: &mut Vec<ElementBinding>);
}

impl TextSource for String {
    fn apply_to(self, initial: &mut String, _bindings: &mut Vec<ElementBinding>) {
        *initial = self;
    }
}

impl TextSource for &str {
    fn apply_to(self, initial: &mut String, _bindings: &mut Vec<ElementBinding>) {
        *initial = self.to_owned();
    }
}

impl TextSource for ReadSignal<String> {
    fn apply_to(self, initial: &mut String, bindings: &mut Vec<ElementBinding>) {
        // Explicit mount-time snapshot (documented, not a subscription).
        *initial = self.try_get().unwrap_or_default();
        bindings.push(ElementBinding::SubscribeText(self));
    }
}

/// Text builder: labels, read-only bound text, and editable fields.
pub struct Text {
    origin: Origin,
    pub(super) style: LayoutStyle,
    pub(super) paint: Paint,
    pub(super) typo: TypoChain,
    pub(super) initial: String,
    spans: Vec<StyledSpan>,
    inline_glyphs: Vec<TextInlineGlyph>,
    inline_paints: Vec<crate::tree::TextInlinePaint>,
    pub(super) text_opacity: std::sync::Arc<[aqua_core::scene::TextOpacityRange]>,
    selection_source: Option<SelectionBinding>,
    interaction_ranges: Vec<aqua_text::TextInteractionRange>,
    selection_auto_scroll: bool,
    text_appearance: Option<TextAppearance>,
    hsl_text_appearance: Option<crate::tree::HslTextAppearance>,
    external_text_input: bool,
    native_text_model: Option<std::rc::Rc<dyn crate::tree::NativeTextModel>>,
    viewport_scroll_max: Option<(f32, f32)>,
    initial_external_selection: Option<(Selection, Option<std::ops::Range<usize>>)>,
    font_size: f32,
    color: Oklch,
    input: bool,
    pub(super) editable: bool,
    pub(super) multiline: bool,
    wrap: bool,
    selectable: bool,
    pub(super) password: bool,
    undo_depth: aqua_text::UndoDepth,
    purpose: aqua_core::TextPurpose,
    placeholder: String,
    overflow: Option<aqua_text::overflow::OverflowMode>,
    placeholder_color: Option<Oklch>,
    hsla_placeholder_color: Option<aqua_core::Hsla>,
    hsl_placeholder_color: Option<aqua_core::HslTextColor>,
    pending: Vec<ElementBinding>,
    children: Vec<Element>,
}

impl Default for Text {
    #[track_caller]
    fn default() -> Self {
        Self {
            origin: Origin::here(),
            style: LayoutStyle::default(),
            paint: Paint::default(),
            typo: TypoChain::default(),
            initial: String::new(),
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
            initial_external_selection: None,
            font_size: 14.0,
            color: Oklch::WHITE,
            input: false,
            editable: false,
            multiline: false,
            wrap: false,
            selectable: false,
            password: false,
            undo_depth: aqua_text::UndoDepth::DEFAULT,
            purpose: aqua_core::TextPurpose::Plain,
            placeholder: String::new(),
            overflow: None,
            placeholder_color: None,
            hsla_placeholder_color: None,
            hsl_placeholder_color: None,
            pending: Vec::new(),
            children: Vec::new(),
        }
    }
}

impl Text {
    /// Start a text builder.
    #[track_caller]
    pub fn builder() -> Self {
        Self::default()
    }

    #[track_caller]
    pub fn input() -> Self {
        let mut field = Self::builder();
        field.input = true;
        field.style(
            Style::new()
                .height(Length::Px(32.0))
                .radius(Length::Px(8.0))
                .padding_insets(aqua_core::Insets::hv(10.0, 7.0)),
        )
    }

    #[track_caller]
    pub fn new(content: impl TextSource) -> Self {
        Self::builder().arg(content)
    }

    layout_sugar!();

    /// Positional content: `Text("hi")`, `Text(title)`, `Text(label_signal)`.
    /// Literals set static text; a [`ReadSignal`] snapshots the initial text
    /// and subscribes `SetText` updates at mount.
    pub fn arg(mut self, value: impl TextSource) -> Self {
        value.apply_to(&mut self.initial, &mut self.pending);
        self
    }

    /// Named content: `Text(value: label)`. Same rules as [`Text::arg`]:
    /// literals are static, signals are dynamic (snapshot + subscribe).
    pub fn value(mut self, value: impl TextSource) -> Self {
        value.apply_to(&mut self.initial, &mut self.pending);
        self
    }

    /// Read-only dynamic text: snapshots now, subscribes `SetText` updates.
    /// Equivalent to passing the signal to [`Text::value`]; kept as the
    /// explicit spelled-out form.
    pub fn value_signal(mut self, source: ReadSignal<String>) -> Self {
        source.apply_to(&mut self.initial, &mut self.pending);
        self
    }

    /// Canonical two-way editable binding: `(read, write)` tuple.
    /// Mount snapshots `read`, subscribes `SetText` updates, enables editing,
    /// and routes `TextChanged` back through `write` (`try_set`, infallible).
    pub fn bind(mut self, editable: (ReadSignal<String>, WriteSignal<String>)) -> Self {
        let (read, write) = editable;
        self.initial = aqua_reactive::read_check::unchecked(|| read.try_get().unwrap_or_default());
        self.editable = true;
        self.pending
            .push(ElementBinding::SubscribeEdit { read, write });
        self
    }

    /// Font size in logical px. Explicit: wins over inherited styles,
    /// and is itself inherited by descendant text.
    pub fn text_style(mut self, style: TextStyle) -> Self {
        self.font_size = style.size_px;
        self.typo.font_size = Some(style.size_px);
        if let Some([h, s, l, a]) = style.hsla_color {
            self.typo.hsla_color = Some(Some(aqua_core::Hsla { h, s, l, a }));
        }
        if let Some([hue_degrees, saturation, lightness, alpha]) = style.hsl_color {
            self.typo.hsl_color = Some(Some(aqua_core::HslTextColor {
                hue_degrees,
                saturation,
                lightness,
                alpha,
            }));
            self.typo.hsla_color = Some(None);
        } else if style.hsla_color.is_some() {
            self.typo.hsl_color = Some(None);
        }
        self.typo.text_style = Some(style);
        self
    }

    pub fn initial_external_selection(
        mut self,
        selection: Selection,
        marked: Option<std::ops::Range<usize>>,
    ) -> Self {
        self.initial_external_selection = Some((selection, marked));
        self
    }

    pub fn viewport_scroll_max(mut self, share: f32, minimum: f32) -> Self {
        self.viewport_scroll_max = Some((share, minimum));
        self
    }

    pub fn external_text_input(mut self, enabled: bool) -> Self {
        self.external_text_input = enabled;
        self
    }

    pub fn native_text_model(
        mut self,
        model: std::rc::Rc<dyn crate::tree::NativeTextModel>,
    ) -> Self {
        self.native_text_model = Some(model);
        self
    }

    pub fn text_appearance(mut self, appearance: TextAppearance) -> Self {
        self.text_appearance = Some(appearance);
        self
    }

    pub fn hsl_text_appearance(mut self, appearance: crate::tree::HslTextAppearance) -> Self {
        self.hsl_text_appearance = Some(appearance);
        self
    }

    pub fn selection_auto_scroll(mut self, enabled: bool) -> Self {
        self.selection_auto_scroll = enabled;
        self
    }

    pub fn interaction_range(mut self, id: u64, range: std::ops::Range<usize>) -> Self {
        self.interaction_ranges
            .push(aqua_text::TextInteractionRange { id, range });
        self.selectable = true;
        self
    }

    pub fn interaction_ranges(mut self, ranges: Vec<aqua_text::TextInteractionRange>) -> Self {
        self.interaction_ranges = ranges;
        self.selectable = true;
        self
    }

    pub fn selection_source(self, slice: SourceSlice) -> Self {
        self.selection_source_in(SelectionDocumentId::default(), slice)
    }

    pub fn selection_source_in(
        mut self,
        document: SelectionDocumentId,
        slice: SourceSlice,
    ) -> Self {
        self.selection_source = Some(SelectionBinding { document, slice });
        self.selectable = true;
        self
    }

    pub fn inline_glyphs(mut self, glyphs: Vec<TextInlineGlyph>) -> Self {
        self.inline_glyphs = glyphs;
        self
    }

    pub fn inline_paints(mut self, paints: Vec<crate::tree::TextInlinePaint>) -> Self {
        self.inline_paints = paints;
        self
    }

    pub fn text_opacity(mut self, ranges: Vec<aqua_core::scene::TextOpacityRange>) -> Self {
        self.text_opacity = ranges.into();
        self
    }

    pub fn spans(mut self, spans: Vec<StyledSpan>) -> Self {
        self.initial = spans.iter().map(|span| span.text.as_str()).collect();
        self.selectable |= spans.iter().any(|span| span.interaction.is_some());
        self.spans = spans;
        self
    }

    pub fn font_size(mut self, size: impl NumberArg) -> Self {
        let size = size.into_f32();
        self.font_size = size;
        self.typo.font_size = Some(size);
        self
    }

    pub fn text_gradient(mut self, gradient: aqua_core::scene::TextGradient) -> Self {
        self.paint.text_gradient = Some(gradient);
        self
    }

    pub fn color(mut self, color: Oklch) -> Self {
        self.color = color;
        self.typo.color = Some(color);
        self.typo.hsla_color = Some(None);
        self.typo.hsl_color = Some(None);
        self
    }

    pub fn hsla_color(mut self, color: aqua_core::Hsla) -> Self {
        self.typo.hsla_color = Some(Some(color));
        self.typo.hsl_color = Some(None);
        self
    }

    pub fn hsl_color(mut self, color: aqua_core::HslTextColor) -> Self {
        self.typo.hsla_color = Some(None);
        self.typo.hsl_color = Some(Some(color));
        self
    }

    /// Editable field (editor-backed, grapheme-safe).
    pub fn editable(mut self, editable: bool) -> Self {
        self.editable = editable;
        self
    }

    /// Multiline editing/wrapping.
    pub fn multiline(mut self, multiline: bool) -> Self {
        if self.input
            && self.style.height
                == crate::style::Extent::Length(Length::Px(if self.multiline {
                    64.0
                } else {
                    32.0
                }))
        {
            self.style.height =
                crate::style::Extent::Length(Length::Px(if multiline { 64.0 } else { 32.0 }));
        }
        self.multiline = multiline;
        self
    }

    /// Wrap static labels at the available width. Explicit: wins over
    /// inherited styles, and is itself inherited by descendant text.
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self.typo.wrap = Some(wrap);
        self
    }

    /// Whether a static label can be selected.
    pub fn selectable(mut self, selectable: bool) -> Self {
        self.selectable = selectable;
        self
    }

    /// Password masking (bullets for measure/display).
    pub fn password(mut self, password: bool) -> Self {
        self.password = password;
        self
    }

    #[must_use]
    pub fn undo_depth(mut self, depth: aqua_text::UndoDepth) -> Self {
        self.undo_depth = depth;
        self
    }

    #[must_use]
    pub fn purpose(mut self, purpose: aqua_core::TextPurpose) -> Self {
        self.purpose = purpose;
        self
    }

    /// Placeholder shown while an editable node is empty (display only —
    /// committed text is unaffected). Ignored for static labels, matching
    /// [`TextContent`](crate::tree::TextContent) semantics.
    pub fn placeholder_color(mut self, color: Oklch) -> Self {
        self.placeholder_color = Some(color);
        self.hsla_placeholder_color = None;
        self.hsl_placeholder_color = None;
        self
    }

    pub fn overflow(mut self, mode: aqua_text::overflow::OverflowMode) -> Self {
        self.overflow = Some(mode);
        self.style.min_width = Length::Px(0.0);
        self.style.flex_shrink = 1.0;
        self.wrap = false;
        self.typo.wrap = Some(false);
        self
    }

    pub fn hsla_placeholder_color(mut self, color: aqua_core::Hsla) -> Self {
        self.placeholder_color = None;
        self.hsla_placeholder_color = Some(color);
        self.hsl_placeholder_color = None;
        self
    }

    pub fn hsl_placeholder_color(mut self, color: aqua_core::HslTextColor) -> Self {
        self.placeholder_color = None;
        self.hsla_placeholder_color = None;
        self.hsl_placeholder_color = Some(color);
        self
    }

    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// Notify when this text field gains or loses keyboard focus.
    pub fn on_focus(mut self, handler: impl Fn(bool) + 'static) -> Self {
        self.pending.push(ElementBinding::OnAction {
            kind: ActionKind::FocusChanged,
            callback: std::boxed::Box::new(move |event| handler(event.focused.unwrap_or(false))),
        });
        self
    }

    /// Submit a single-line field with Enter. Pointer presses do not submit.
    pub fn on_submit(mut self, handler: impl Fn() + 'static) -> Self {
        self.pending.push(ElementBinding::OnAction {
            kind: ActionKind::Submit,
            callback: std::boxed::Box::new(move |_| handler()),
        });
        self
    }

    /// Append a child element (rare for text; supported for uniformity).
    pub fn child(mut self, child: impl Into<Element>) -> Self {
        self.children.push(child.into());
        self
    }

    /// Append several children in call order (arrays, `Vec`s, and lazy
    /// iterators all work). Repeated calls append; existing single-child
    /// calls remain valid.
    pub fn children<I, E>(mut self, children: I) -> Self
    where
        I: IntoIterator<Item = E>,
        E: Into<Element>,
    {
        for c in children {
            self.children.push(c.into());
        }
        self
    }

    /// Finish as an [`Element`].
    pub fn build(mut self) -> Element {
        let children = std::mem::take(&mut self.children);
        let bindings = std::mem::take(&mut self.pending);
        Element {
            origin: self.origin,
            part: self.input.then_some(Part::Field),
            kind: ElementKind::Text(std::boxed::Box::new(self)),
            key: None,
            role: None,
            collection_semantics: None,
            children,
            synth: Vec::new(),
            bindings,
        }
    }
}

impl Stylable for Text {
    fn style_parts(&mut self) -> (&mut LayoutStyle, &mut Paint, &mut TypoChain) {
        (&mut self.style, &mut self.paint, &mut self.typo)
    }

    fn post_style(&mut self, style: &Style) {
        if let Some(v) = style.font_size_opt() {
            self.font_size = v;
        }
        if let Some(v) = style.text_color_opt() {
            self.color = v;
        }
        if let Some(v) = style.text_wrap_opt() {
            self.wrap = v;
        }
    }
}

impl Element {
    /// Rebuild a text node's backing store in place for a static<->editable
    /// mode change. The node id survives; committed text and caret carry over
    /// (collapsed to the caret for labels); undo history resets with the new
    /// backing — a genuine mode change, never a silent morph. Cosmetic props
    /// are applied by the caller afterwards; the measure leaf re-syncs here
    /// because display metrics may change with the backing.
    pub(super) fn switch_text_backing(tree: &mut UiTree, id: NodeId, t: &Text) -> bool {
        let (text, caret) = match tree.get(id) {
            Some(rec) => match &rec.kind {
                NodeKind::Text(tc) => (tc.text().to_string(), tc.caret()),
                _ => return false,
            },
            None => return false,
        };
        let mut fresh = if t.editable {
            TextContent::editable(text, t.multiline)
        } else {
            TextContent::label(text)
        };
        // Carry the caret across the backing switch (clamped to grapheme
        // boundaries by the editor/selection constructors).
        let end = fresh.text().len();
        match &mut fresh.backing {
            TextBacking::Editable(ed) => {
                ed.set_undo_depth(t.undo_depth);
                ed.set_caret(caret.unwrap_or(end));
            }
            TextBacking::Static(_) => {
                fresh.selection = Some(Selection::caret_at(caret.unwrap_or(0)));
            }
        }
        match tree.get_mut(id) {
            Some(rec) => match &mut rec.kind {
                NodeKind::Text(cur) => **cur = fresh,
                _ => return false,
            },
            None => return false,
        }
        tree.sync_text_leaf(id);
        true
    }

    pub(super) fn refresh_text(
        tree: &mut UiTree,
        id: NodeId,
        initial: &str,
        t: &Text,
        preserve_editing: bool,
        eff: &Typography,
    ) {
        if let Some(rec) = tree.get_mut(id)
            && let NodeKind::Text(ref mut tc) = rec.kind
        {
            tc.text_style = eff.text_style.clone();
            tc.spans = t.spans.clone();
            tc.inline_glyphs = t.inline_glyphs.clone();
            tc.inline_paints = t.inline_paints.clone();
            tc.text_opacity = t.text_opacity.clone();
            tc.selection_source = t.selection_source.clone();
            tc.interaction_ranges = t.interaction_ranges.clone();
            tc.selection_auto_scroll = t.selection_auto_scroll;
            tc.text_appearance = t.text_appearance;
            tc.hsl_text_appearance = t.hsl_text_appearance;
            tc.external_text_input = t.external_text_input;
            tc.native_text_model = t.native_text_model.clone();
            tc.viewport_scroll_max = t.viewport_scroll_max;
            tc.font_size = eff.font_size;
            tc.color = eff.color;
            tc.selectable = t.selectable;
            tc.wrap = eff.wrap || t.multiline;
            tc.password = t.password;
            tc.purpose = t.purpose;
            tc.placeholder = t.placeholder.clone();
            tc.overflow = t.overflow;
            tc.placeholder_color = t.placeholder_color;
            tc.hsla_placeholder_color = t.hsla_placeholder_color;
            tc.hsl_placeholder_color = t.hsl_placeholder_color;
            if let TextBacking::Editable(editor) = &mut tc.backing {
                editor.set_undo_depth(t.undo_depth);
            }
        }
        // `set_text` no-ops on equality and preserves editor state; in-flight
        // edits already committed through `TextChanged` before any re-sync.
        // Skipped for uncontrolled editors: their content is local state.
        if !preserve_editing {
            tree.set_text(id, initial);
        }
        tree.sync_text_leaf_if_changed(id);
    }
}

pub(super) fn text_content(t: &Text, eff: &Typography) -> TextContent {
    let mut tc = if t.editable {
        TextContent::editable(t.initial.clone(), t.multiline)
    } else {
        TextContent::label(t.initial.clone())
    };
    tc.text_style = eff.text_style.clone();
    tc.spans = t.spans.clone();
    tc.inline_glyphs = t.inline_glyphs.clone();
    tc.inline_paints = t.inline_paints.clone();
    tc.text_opacity = t.text_opacity.clone();
    tc.selection_source = t.selection_source.clone();
    tc.interaction_ranges = t.interaction_ranges.clone();
    tc.selection_auto_scroll = t.selection_auto_scroll;
    tc.text_appearance = t.text_appearance;
    tc.hsl_text_appearance = t.hsl_text_appearance;
    tc.external_text_input = t.external_text_input;
    tc.native_text_model = t.native_text_model.clone();
    tc.viewport_scroll_max = t.viewport_scroll_max;
    tc.font_size = eff.font_size;
    tc.color = eff.color;
    tc.selectable = t.selectable;
    tc.wrap = eff.wrap || t.multiline;
    tc.password = t.password;
    tc.purpose = t.purpose;
    tc.placeholder = t.placeholder.clone();
    tc.overflow = t.overflow;
    tc.placeholder_color = t.placeholder_color;
    tc.hsla_placeholder_color = t.hsla_placeholder_color;
    tc.hsl_placeholder_color = t.hsl_placeholder_color;
    if let TextBacking::Editable(editor) = &mut tc.backing {
        editor.set_undo_depth(t.undo_depth);
    }
    if t.external_text_input
        && let (Some((selection, marked)), TextBacking::Editable(editor)) =
            (&t.initial_external_selection, &mut tc.backing)
    {
        editor.set_external_projection(&t.initial, *selection, marked.clone());
    }
    tc
}
