use aqua_core::Oklch;
use aqua_text::TextStyle;

use super::{Element, ElementKind};
use crate::style::{LayoutStyle, Paint, Style, Typography};
use crate::theme::Part;

/// Numeric property values: integer literals (`gap: 16`) and floats both work.
pub trait NumberArg {
    /// Convert to logical px / unitless float.
    fn into_f32(self) -> f32;
}

impl NumberArg for i32 {
    fn into_f32(self) -> f32 {
        self as f32
    }
}

impl NumberArg for u32 {
    fn into_f32(self) -> f32 {
        self as f32
    }
}

impl NumberArg for usize {
    fn into_f32(self) -> f32 {
        self as f32
    }
}

impl NumberArg for f32 {
    fn into_f32(self) -> f32 {
        self
    }
}

impl NumberArg for f64 {
    fn into_f32(self) -> f32 {
        self as f32
    }
}

/// Explicit typography overrides carried by every builder.
///
/// Only typography (font size, text color, static wrap) inherits down the
/// element tree — never layout or paint. Each builder records exactly the
/// fields the author set explicitly (via [`Style`] or the direct text
/// setters); at lowering, a child's effective typography is its own
/// overrides over its parent's, resolved against [`Typography::default()`].
/// A builder that sets nothing inherits everything.
///
/// Sealed implementation detail (only constructed inside this module).
#[doc(hidden)]
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TypoChain {
    pub(super) text_style: Option<TextStyle>,
    pub(super) font_size: Option<f32>,
    pub(super) color: Option<Oklch>,
    pub(super) hsla_color: Option<Option<aqua_core::Hsla>>,
    pub(super) hsl_color: Option<Option<aqua_core::HslTextColor>>,
    pub(super) wrap: Option<bool>,
}

impl TypoChain {
    /// Child chain: own explicit fields win, otherwise the parent's.
    pub(crate) fn child(&self, own: &TypoChain) -> TypoChain {
        TypoChain {
            text_style: match (&own.text_style, &self.text_style) {
                (Some(own_style), Some(parent_style)) if own_style.letter_spacing_em.is_none() => {
                    Some(TextStyle {
                        letter_spacing_em: parent_style.letter_spacing_em,
                        ..own_style.clone()
                    })
                }
                (Some(own_style), _) => Some(own_style.clone()),
                (None, parent_style) => parent_style.clone(),
            },
            font_size: own.font_size.or(self.font_size),
            color: own.color.or(self.color),
            hsla_color: own.hsla_color.or(self.hsla_color),
            hsl_color: own.hsl_color.or(self.hsl_color),
            wrap: own.wrap.or(self.wrap),
        }
    }

    /// Resolve against the tree defaults (14px / WHITE / no wrap).
    pub(super) fn resolve(&self) -> Typography {
        let base = Typography::default();
        let mut text_style = crate::style::with_root_letter_spacing(
            self.text_style.clone().unwrap_or(base.text_style),
        );
        if let Some(color) = self.hsla_color {
            text_style.hsla_color = color.map(|c| [c.h, c.s, c.l, c.a]);
        }
        if let Some(color) = self.hsl_color {
            text_style.hsl_color =
                color.map(|c| [c.hue_degrees, c.saturation, c.lightness, c.alpha]);
        }
        Typography {
            text_style,
            font_size: self.font_size.unwrap_or(base.font_size),
            color: self.color.unwrap_or(base.color),
            wrap: self.wrap.unwrap_or(base.wrap),
        }
    }
}

/// Mutable resolution targets for one builder: its resolved layout, its
/// resolved paint (rendered for every node kind — no wrapper nodes, no
/// dropped fields), and its explicit typography overrides (always present —
/// every builder propagates inheritance).
///
/// Sealed implementation detail (all implementors live in this module).
#[doc(hidden)]
pub trait Stylable {
    /// Borrow the resolved parts. Implemented by destructuring the
    /// builder's fields so the three borrows are disjoint.
    fn style_parts(&mut self) -> (&mut LayoutStyle, &mut Paint, &mut TypoChain);
    /// Post-apply hook for builders whose rendered props live outside
    /// `LayoutStyle`/`Paint` (text's own fields mirror its explicit type).
    /// Default: none.
    fn post_style(&mut self, _style: &Style) {}
}

/// Seal for [`StyleArg`]: only [`Style`] and [`LayoutStyle`] (by value or
/// reference) are valid `.style(...)` arguments. External implementations
/// are impossible by construction, so the public trait stays closed while
/// [`Stylable`] remains a hidden implementation detail.
mod private {
    use crate::style::{LayoutStyle, Style};

    pub trait Sealed {}
    impl Sealed for Style {}
    impl Sealed for &Style {}
    impl Sealed for LayoutStyle {}
    impl Sealed for &LayoutStyle {}
}

/// Argument accepted by every builder's `.style(...)`: a partial [`Style`]
/// (explicitly-set fields merge in call order; unset fields never clobber)
/// or a legacy total [`LayoutStyle`] (replaces the resolved layout, the
/// historical theme-adapter behavior). Sealed: implementable only for the
/// two style types above.
pub trait StyleArg: private::Sealed {
    /// Apply onto a builder's resolved parts.
    fn apply(&self, target: &mut dyn Stylable);
    /// Record onto a collection descriptor's ordered style list (same
    /// merge semantics: partial styles merge, legacy layouts replace).
    fn push_onto(&self, out: &mut Vec<Style>);
}

impl StyleArg for Style {
    #[inline]
    fn apply(&self, target: &mut dyn Stylable) {
        {
            let (layout, paint, typo) = target.style_parts();
            // Every builder carries a real `Paint`; the tree renders it for
            // every node kind (whole-node opacity, border-only, clip) with
            // no wrapper nodes. Nothing is dropped here: per-corner radii
            // are rejected loudly at lowering (see `LowerError`).
            self.apply_to(layout, paint);
            if let Some(style) = self.text_style_opt() {
                if let Some([h, s, l, a]) = style.hsla_color {
                    typo.hsla_color = Some(Some(aqua_core::Hsla { h, s, l, a }));
                }
                if let Some([hue_degrees, saturation, lightness, alpha]) = style.hsl_color {
                    typo.hsl_color = Some(Some(aqua_core::HslTextColor {
                        hue_degrees,
                        saturation,
                        lightness,
                        alpha,
                    }));
                    typo.hsla_color = Some(None);
                } else if style.hsla_color.is_some() {
                    typo.hsl_color = Some(None);
                }
                typo.text_style = Some(style.clone());
            }
            if let Some(v) = self.font_size_opt() {
                typo.font_size = Some(v);
            }
            if let Some(v) = self.text_color_opt() {
                typo.color = Some(v);
            }
            if let Some(v) = self.hsla_text_color_opt() {
                typo.hsla_color = Some(v);
            }
            if let Some(v) = self.hsl_text_color_opt() {
                typo.hsl_color = Some(v);
            }
            if let Some(v) = self.text_wrap_opt() {
                typo.wrap = Some(v);
            }
        }
        target.post_style(self);
    }

    fn push_onto(&self, out: &mut Vec<Style>) {
        out.push(self.clone());
    }
}

impl StyleArg for &Style {
    #[inline]
    fn apply(&self, target: &mut dyn Stylable) {
        (*self).apply(target);
    }

    fn push_onto(&self, out: &mut Vec<Style>) {
        out.push((*self).clone());
    }
}

impl StyleArg for LayoutStyle {
    #[inline]
    fn apply(&self, target: &mut dyn Stylable) {
        let (layout, _, _) = target.style_parts();
        *layout = self.clone();
    }

    fn push_onto(&self, out: &mut Vec<Style>) {
        out.push(resolved_layout_style(self));
    }
}

impl StyleArg for &LayoutStyle {
    #[inline]
    fn apply(&self, target: &mut dyn Stylable) {
        (*self).apply(target);
    }

    fn push_onto(&self, out: &mut Vec<Style>) {
        out.push(resolved_layout_style(self));
    }
}

/// Convert a resolved [`LayoutStyle`] into an equivalent total [`Style`]:
/// every layout field is set explicitly (later partial styles still merge
/// over per field), paint fields stay unset (a legacy layout replaces the
/// layout and leaves paint alone). Uses only public setters — no access to
/// `Style` internals is required.
fn resolved_layout_style(layout: &LayoutStyle) -> Style {
    use taffy::style::{AlignItems, JustifyContent};
    let mut s = Style::new()
        .width_extent(layout.width)
        .height_extent(layout.height)
        .min_width(layout.min_width)
        .min_height(layout.min_height)
        .max_width(layout.max_width)
        .max_height(layout.max_height)
        .flex_grow(layout.flex_grow)
        .flex_shrink(layout.flex_shrink)
        .axis(layout.axis)
        .wrap(layout.wrap)
        .align(layout.align)
        .justify(layout.justify)
        .align_content(layout.align_content)
        .flex_basis(layout.flex_basis)
        .order(layout.order)
        .gap_spacing(layout.gap)
        .padding_edges(layout.padding)
        .margin_edges(layout.margin);
    s = match layout.aspect_ratio {
        Some(ratio) => s.aspect_ratio(ratio),
        None => s.clear_aspect_ratio(),
    };
    s = match layout.align_self {
        Some(a) => s.align_self(a),
        None => s.clear_align_self(),
    };
    s = match layout.column_gap {
        Some(g) => s.column_gap_spacing(g),
        None => s.clear_column_gap(),
    };
    s = match layout.row_gap {
        Some(g) => s.row_gap_spacing(g),
        None => s.clear_row_gap(),
    };
    s = match layout.grid_columns.clone() {
        Some(t) => s.grid_columns_template(t),
        None => s.clear_grid_columns(),
    };
    s = match layout.grid_rows.clone() {
        Some(t) => s.grid_rows_template(t),
        None => s.clear_grid_rows(),
    };
    s = s
        .grid_auto_columns(layout.grid_auto_columns.clone())
        .grid_auto_rows(layout.grid_auto_rows.clone())
        .grid_flow(layout.grid_flow)
        .grid_column(layout.grid_column)
        .grid_row(layout.grid_row);
    s = match layout.absolute {
        Some(a) => s.absolute(a),
        None => s.clear_absolute(),
    };
    // Touch the imported names so refactors that drop a field mapping fail
    // loudly at build time instead of silently changing semantics.
    let _: AlignItems = layout.align;
    let _: JustifyContent = layout.justify;
    s
}

/// Shared layout sugar implemented once per builder (each builder holds its
/// own [`LayoutStyle`]).
macro_rules! layout_sugar {
    () => {
        pub fn align(mut self, value: crate::style::Align) -> Self {
            self.style.align = value.into();
            self
        }
        pub fn justify(mut self, value: crate::style::Justify) -> Self {
            self.style.justify = value.into();
            self
        }
        pub fn layout_boundary(self, size: aqua_core::Size) -> Element {
            self.build().layout_boundary(size)
        }
        /// Main axis (`"row"` / `"column"`, or an [`Axis`]).
        pub fn layout(mut self, axis: impl Into<Axis>) -> Self {
            self.style.axis = axis.into();
            self
        }

        /// Gap between children, both axes.
        pub fn gap(mut self, gap: impl Into<Length>) -> Self {
            self.style.gap = gap.into().into();
            self
        }

        /// Fixed width (`200` → `Px(200)`).
        pub fn width(mut self, width: impl Into<crate::style::Extent>) -> Self {
            self.style.width = width.into();
            self
        }

        /// Fixed height.
        pub fn height(mut self, height: impl Into<crate::style::Extent>) -> Self {
            self.style.height = height.into();
            self
        }

        /// Uniform inner spacing in logical px.
        pub fn padding(mut self, padding: impl Into<Length>) -> Self {
            self.style.padding = crate::style::Edges::uniform(padding.into().into());
            self
        }

        pub fn style(mut self, style: impl StyleArg) -> Self {
            style.apply(&mut self);
            self
        }

        /// Apply several styles in order: equivalent to calling
        /// [`.style`](Self::style) once per entry. Fixed arrays, vecs, and
        /// slices all work (`impl AsRef<[Style]>`).
        pub fn styles(mut self, styles: impl AsRef<[Style]>) -> Self {
            for s in styles.as_ref() {
                s.apply(&mut self);
            }
            self
        }

        /// Background fill. Rendered for every node kind (no wrapper).
        pub fn fill(mut self, color: Oklch) -> Self {
            self.paint.fill = Some(color);
            self
        }

        /// Uniform corner radius. Per-corner radii are not renderable and
        /// are rejected loudly at lowering — use this, not `corners`.
        pub fn radius(mut self, radius: impl NumberArg) -> Self {
            self.paint.radius = crate::style::Radius::Px(radius.into_f32());
            self
        }

        /// Uniform border: `(width, color)` tuple (single-expression friendly).
        /// Border-only (no fill) still renders.
        pub fn border(mut self, border: (impl NumberArg, Oklch)) -> Self {
            self.paint.border = Some(crate::style::Border {
                width: border.0.into_f32(),
                color: border.1,
            });
            self
        }

        /// Clip children to this node's bounds.
        pub fn clip(mut self, clip: bool) -> Self {
            self.paint.clip = clip;
            self
        }

        /// Group opacity multiplier 0..=1. Applies to the whole styled
        /// node: background, content, and children.
        pub fn opacity(mut self, opacity: impl NumberArg) -> Self {
            self.paint.opacity = Some(opacity.into_f32());
            self
        }

        /// Replace the whole paint block.
        pub fn paint(mut self, paint: Paint) -> Self {
            self.paint = paint;
            self
        }

        pub fn animate(mut self, animate: aqua_style::motion::Animate) -> Self {
            let spec = self.paint.motion.take().unwrap_or_default();
            self.paint.motion = Some(spec.with_animate(animate));
            self
        }

        pub fn presence(mut self, presence: aqua_style::motion::Presence) -> Self {
            let spec = self.paint.motion.take().unwrap_or_default();
            self.paint.motion = Some(spec.with_presence(presence));
            self
        }
    };
}

macro_rules! stylable {
    ($t:ty) => {
        impl Stylable for $t {
            #[inline]
            fn style_parts(&mut self) -> (&mut LayoutStyle, &mut Paint, &mut TypoChain) {
                (&mut self.style, &mut self.paint, &mut self.typo)
            }
        }
    };
}

macro_rules! default_via_builder {
    ($t:ty) => {
        impl Default for $t {
            #[track_caller]
            fn default() -> Self {
                Self::builder()
            }
        }
    };
}

impl Element {
    pub(crate) fn typography_in(&self, parent: &TypoChain, local: &TypoChain) -> TypoChain {
        let mut typography = parent.child(local);
        if typography.text_style.is_none()
            && matches!(
                self.part,
                Some(Part::Button | Part::Tab(_) | Part::Label | Part::Header)
            )
        {
            typography.text_style = Some(TextStyle {
                weight: aqua_text::FontWeight::MEDIUM,
                ..Default::default()
            });
        }
        if self.part == Some(Part::Tooltip) {
            typography.font_size.get_or_insert(12.0);
        }
        typography
    }

    /// This element's own explicit typography overrides (`None`-equivalent
    /// empty for fragments, which carry no props of their own).
    pub(crate) fn typo_chain(&self) -> TypoChain {
        match &self.kind {
            ElementKind::Box(b) => b.typo.as_deref().cloned().unwrap_or_default(),
            ElementKind::Text(t) => t.typo.clone(),
            ElementKind::Media(m) => m.typo.clone(),
            ElementKind::Scroll(s) => s.typo.clone(),
            ElementKind::Canvas(c) => c.typo.clone(),
            ElementKind::Viewport3D(v) => v.typo.clone(),
            ElementKind::Button(b) => b.typo.clone(),
            ElementKind::Checkbox(c) => c.typo.clone(),
            ElementKind::Slider(s) => s.typo.clone(),
            ElementKind::Dropdown(d) => d.typo.clone(),
            ElementKind::Tabs(t) => t.typo.clone(),
            ElementKind::Dynamic(d) => d.typo.clone(),
            ElementKind::Collection(d) => {
                let mut typo = TypoChain::default();
                for style in &d.styles {
                    if let Some(value) = style.text_style_opt() {
                        if let Some([h, s, l, a]) = value.hsla_color {
                            typo.hsla_color = Some(Some(aqua_core::Hsla { h, s, l, a }));
                        }
                        if let Some([hue_degrees, saturation, lightness, alpha]) = value.hsl_color {
                            typo.hsl_color = Some(Some(aqua_core::HslTextColor {
                                hue_degrees,
                                saturation,
                                lightness,
                                alpha,
                            }));
                            typo.hsla_color = Some(None);
                        } else if value.hsla_color.is_some() {
                            typo.hsl_color = Some(None);
                        }
                        typo.text_style = Some(value.clone());
                    }
                    if let Some(v) = style.font_size_opt() {
                        typo.font_size = Some(v);
                    }
                    if let Some(v) = style.text_color_opt() {
                        typo.color = Some(v);
                    }
                    if let Some(v) = style.hsla_text_color_opt() {
                        typo.hsla_color = Some(v);
                    }
                    if let Some(v) = style.hsl_text_color_opt() {
                        typo.hsl_color = Some(v);
                    }
                    if let Some(v) = style.text_wrap_opt() {
                        typo.wrap = Some(v);
                    }
                }
                typo
            }
            ElementKind::Fragment => TypoChain::default(),
        }
    }
}

pub(super) use {default_via_builder, layout_sugar, stylable};
