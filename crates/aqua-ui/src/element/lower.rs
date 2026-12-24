use aqua_core::Point;

use super::text::text_content;
use super::{Element, ElementBinding, ElementKind, TypoChain};
use crate::collection_runtime::{
    validate_descriptor, validate_snapshot, CollectionDescriptor, CollectionError, CollectionRole,
};
use crate::controls::{Control, SelectControl, SliderControl, TabsControl};
use crate::style::Paint;
use crate::tree::{
    hash_key, BoxContent, CanvasContent, MediaContent, NodeKind, NodeSpec, ScrollContent,
    TextContent, ViewportContent,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LowerError {
    InvalidBinding(&'static str),
    InvalidTransform,
    InvalidContentBlur,
    InvalidTextColorMap,
    InvalidTextOpacity,
    InvalidMediaSource,
    InvalidFocusRing,
    KeyedFragment { children: usize },
    DynamicWithoutSource,
    NonUniformCorners,
    CollectionChildren,
    Collection(CollectionError),
}

impl std::fmt::Display for LowerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LowerError::InvalidBinding(message) => f.write_str(message),
            LowerError::InvalidTransform => write!(
                f,
                "subtree transform requires finite components and a nonzero determinant"
            ),
            LowerError::InvalidFocusRing => {
                write!(f, "focus ring requires a finite nonnegative width")
            }
            LowerError::InvalidMediaSource => write!(
                f,
                "media requires finite position and a nonempty source rectangle within 0..=1"
            ),
            LowerError::InvalidTextColorMap => write!(
                f,
                "text color map requires finite ordered bounds and strength in 0..=1"
            ),
            LowerError::InvalidTextOpacity => write!(
                f,
                "text opacity ranges require ordered nonoverlapping UTF-8 byte boundaries and finite opacity in 0..=1"
            ),
            LowerError::InvalidContentBlur => {
                write!(f, "content blur requires a finite nonnegative radius")
            }
            LowerError::KeyedFragment { children } => write!(
                f,
                "keyed fragment flattened to {children} children (expected exactly 1); \
                 wrap the content in a Box or move key() around a single node"
            ),
            LowerError::DynamicWithoutSource => {
                write!(f, "Dynamic built without .value(source)")
            }
            LowerError::NonUniformCorners => {
                write!(
                    f,
                    "per-corner radii (corners) with unequal values have no scene seam; \
                     use uniform radius instead"
                )
            }
            LowerError::CollectionChildren => {
                write!(
                    f,
                    "collection containers are window-managed: rows come from \
                     the source snapshot, explicit children would be dropped"
                )
            }
            LowerError::Collection(e) => write!(f, "collection invalid: {e}"),
        }
    }
}

impl std::error::Error for LowerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            LowerError::Collection(e) => Some(e),
            _ => None,
        }
    }
}

/// Reject truly non-uniform per-corner radii: the scene seam renders only
/// `corners.top_left`, so an all-equal value round-trips exactly while
/// unequal values would silently misrender. Uniform values pass through for
/// the emitter; direct [`UiTree::set_paint`] applies without validation
/// (authored values are validated here, at lowering/refresh).
pub(super) fn check_paint(paint: &Paint) -> Result<(), LowerError> {
    if let Some(transform) = paint.transform
        && (![
            transform.a,
            transform.b,
            transform.c,
            transform.d,
            transform.tx,
            transform.ty,
        ]
        .into_iter()
        .all(f32::is_finite)
            || (transform.a * transform.d - transform.b * transform.c).abs() <= f32::EPSILON)
    {
        return Err(LowerError::InvalidTransform);
    }
    if let crate::style::FocusRing::Custom(ring) = paint.focus_ring
        && (!ring.width.is_finite() || ring.width < 0.0)
    {
        return Err(LowerError::InvalidFocusRing);
    }
    if paint.text_color_map.is_some_and(|map| {
        ![map.start, map.end, map.strength]
            .iter()
            .all(|value| value.is_finite())
            || map.start >= map.end
            || !(0.0..=1.0).contains(&map.strength)
    }) {
        return Err(LowerError::InvalidTextColorMap);
    }
    if paint
        .content_blur
        .is_some_and(|radius| !radius.is_finite() || radius < 0.0)
    {
        return Err(LowerError::InvalidContentBlur);
    }

    Ok(())
}

/// Lower a collection element to its container SHELL (agreed shell contract
/// with the View driver owner, via parent):
///
/// - Virtual list root: `Scroll` viewport. Normal list root: `Box` column.
/// - Table root: `Box` column in BOTH modes (discriminant 0, styled column,
///   `Role::Table` applied by the driver) — never `Scroll`, otherwise the
///   header would clip wrong. The driver creates the header clip `Box` and
///   the body (`Scroll` virtual / `Box` normal) as children: the header
///   sits outside the vertical body viewport (clipping guaranteed) and
///   mirrors the body's horizontal scroll offset.
/// - Shell-only: NO `row()`/`header()`/`layout()` factory calls and NO
///   children. Factories run exactly once per mounted row inside the driver
///   (which also binds); lowering must not spend any (consumer test: 32
///   factories for 32 rows, one header call).
/// - Virtualized containers whose authored height is unbounded (`Auto`)
///   default to viewport fill (`Pct(100)`): an Auto virtual root would
///   otherwise expand to the total spacer height and defeat windowing. When
///   the parent is itself unbounded, the driver clamps the windowing
///   viewport to the UiApp viewport (root virtual list, no explicit height,
///   at 600x400 mounts ~30 rows, never 100k).
/// - Every shell node is `collection_managed` (both modes): refresh keeps
///   container style/paint and never touches children or scroll offsets —
///   the driver reconciles the snapshot and owns realization end to end.
fn lower_collection(
    el: &Element,
    desc: &CollectionDescriptor,
    _inherited: &TypoChain,
) -> Result<Vec<NodeSpec>, LowerError> {
    use crate::collection_runtime::shell_style;
    if !el.children.is_empty() || !el.synth.is_empty() {
        return Err(LowerError::CollectionChildren);
    }
    validate_descriptor(desc).map_err(LowerError::Collection)?;
    let mut keys_read = 0;
    if desc.shape_epoch.is_none() && desc.source.snapshot().is_none() {
        keys_read = validate_snapshot(desc.source.as_ref()).map_err(LowerError::Collection)?;
    }
    let (layout, paint) = shell_style(desc);
    check_paint(&paint)?;
    let key = el.key.clone().map(hash_key);
    let is_table = desc.source.role() == CollectionRole::Table;
    let mut root = if is_table || !desc.virtualized {
        // Table root is Box in both modes (header clips wrong under Scroll);
        // a normal list is a plain column. Empty until the driver realizes.
        NodeSpec::new(NodeKind::Box(BoxContent::new(paint.clone())), layout)
    } else {
        NodeSpec::new(
            NodeKind::Scroll(ScrollContent {
                offset: Point::ZERO,
            }),
            layout,
        )
    };
    // Same paint convention as `lower_one`: boxes through the legacy slot,
    // everything else through the generic seam.
    root.paint = paint;
    root.key = key;
    root.origin = el.origin;
    root.keys_read =
        u32::try_from(keys_read).expect("invariant: a collection holds fewer than 2^32 rows");
    root.collection_managed = true;
    Ok(vec![root])
}

fn lower_one(el: &Element, inherited: &TypoChain) -> Result<NodeSpec, LowerError> {
    let paint = el.resolved_paint();
    check_paint(&paint)?;
    if let ElementKind::Media(media) = &el.kind {
        let source = media.source;
        if ![
            media.position.x,
            media.position.y,
            source.x,
            source.y,
            source.w,
            source.h,
        ]
        .iter()
        .all(|value| value.is_finite())
            || source.x < 0.0
            || source.y < 0.0
            || source.w <= 0.0
            || source.h <= 0.0
            || source.right() > 1.0
            || source.bottom() > 1.0
        {
            return Err(LowerError::InvalidMediaSource);
        }
    }
    let mut spec = match &el.kind {
        ElementKind::Box(b) => {
            let mut spec = NodeSpec::new(
                NodeKind::Box(BoxContent::new(b.paint.resolve())),
                b.style.as_ref().clone(),
            );
            spec.control = b.control.clone();
            spec
        }
        ElementKind::Text(t) => {
            if !crate::tree::valid_text_opacity(&t.initial, &t.text_opacity) {
                return Err(LowerError::InvalidTextOpacity);
            }
            let eff = inherited.child(&t.typo).resolve();
            NodeSpec::new(NodeKind::text(text_content(t, &eff)), t.style.clone())
        }
        ElementKind::Media(m) => NodeSpec::new(
            NodeKind::Media(MediaContent {
                image: m.image.clone(),
                opacity: m.opacity,
                fit: m.fit,
                position: m.position,
                source: m.source,
            }),
            m.style.clone(),
        ),
        ElementKind::Scroll(s) => {
            let mut spec = NodeSpec::new(
                NodeKind::Scroll(ScrollContent { offset: s.offset }),
                s.style.clone(),
            );
            spec.preserve_scroll_offset = s.preserve_offset;
            spec
        }
        ElementKind::Canvas(c) => {
            let style = c.style.clone();
            NodeSpec::new(NodeKind::Canvas(CanvasContent { painter: None }), style)
        }
        ElementKind::Viewport3D(v) => NodeSpec::new(
            NodeKind::Viewport3D(ViewportContent {
                viewport: v.viewport,
                layer: v.layer,
            }),
            v.style.clone(),
        ),
        ElementKind::Button(b) => NodeSpec::new(
            NodeKind::Box(BoxContent::new(b.paint.clone())),
            b.style.clone(),
        ),
        ElementKind::Checkbox(c) => NodeSpec::new(
            NodeKind::Box(BoxContent::new(c.paint.clone())),
            c.style.clone(),
        ),
        ElementKind::Slider(s) => {
            let mut spec = NodeSpec::new(
                NodeKind::Box(BoxContent::new(s.paint.clone())),
                s.style.clone(),
            );
            spec.control = Some(std::boxed::Box::new(Control::Slider(SliderControl {
                range: s.range,
                value: s.range.snap(s.value),
                on_change: s.on_change.clone(),
            })));
            spec
        }
        ElementKind::Dropdown(d) => {
            let mut spec = NodeSpec::new(
                NodeKind::Box(BoxContent::new(d.paint.clone())),
                d.style.clone(),
            );
            if !d.options.is_empty() {
                spec.control = Some(std::boxed::Box::new(Control::Select(SelectControl::new(
                    d.options.clone(),
                    d.selected,
                    d.on_select.clone(),
                ))));
            }
            spec
        }
        ElementKind::Tabs(t) => {
            let mut spec = NodeSpec::new(
                NodeKind::Box(BoxContent::new(t.paint.clone())),
                t.style.clone(),
            );
            spec.control = Some(std::boxed::Box::new(Control::Tabs(TabsControl {
                count: t.tabs.len(),
                selected: t.selected.min(t.tabs.len().saturating_sub(1)),
                on_select: t.on_select.clone(),
            })));
            spec
        }
        ElementKind::Dynamic(d) => {
            let Some(source) = &d.source else {
                return Err(LowerError::DynamicWithoutSource);
            };
            let eff = inherited.child(&d.typo).resolve();
            let mut tc = TextContent::label(source.try_get().unwrap_or_default());
            tc.text_style = eff.text_style.clone();
            tc.font_size = eff.font_size;
            tc.color = eff.color;
            tc.wrap = eff.wrap;
            NodeSpec::new(NodeKind::text(tc), d.style.clone())
        }
        ElementKind::Collection(_) => {
            unreachable!("collections route through lower_specs_in, never lower_one")
        }
        ElementKind::Fragment => {
            unreachable!("fragments are spliced by lower_specs, never lowered directly")
        }
    };

    for binding in &el.bindings {
        if let ElementBinding::Install(installation) = binding {
            installation
                .validate(&spec.kind)
                .map_err(LowerError::InvalidBinding)?;
        }
    }
    if el.part.is_some()
        && let NodeKind::Box(content) = &mut spec.kind
    {
        content.set_paint(paint.clone());
    }
    spec.paint = paint;
    spec.collection_managed = el.bindings.iter().any(|binding| matches!(binding, ElementBinding::Install(installation) if installation.owns_children()));
    spec.key = el.key.clone().map(hash_key);
    spec.origin = el.origin;
    Ok(spec)
}

/// Lower an element to specs, splicing fragments structurally (no artificial
/// nodes). A keyed fragment collapses onto its single child; any other keyed
/// fragment is an error (the key would silently vanish).
///
/// Typography inheritance threads through the element ancestry: each level
/// merges its own explicit overrides over its parent's chain. Layout and
/// paint never inherit — only explicitly set fields travel.
pub fn lower_specs(el: &Element) -> Result<Vec<NodeSpec>, LowerError> {
    lower_specs_in(el, &TypoChain::default())
}

pub(crate) fn lower_specs_in(
    el: &Element,
    inherited: &TypoChain,
) -> Result<Vec<NodeSpec>, LowerError> {
    if let ElementKind::Collection(desc) = &el.kind {
        // Window-managed containers lower through the collection path
        // (initial window + spacers + header); the driver owns updates.
        return lower_collection(el, desc, inherited);
    }
    if matches!(el.kind, ElementKind::Fragment) {
        let flat = el.flat_children();
        if el.key.is_some() {
            if flat.len() != 1 {
                return Err(LowerError::KeyedFragment {
                    children: flat.len(),
                });
            }
            let mut spec = lower_specs_in(flat[0], inherited)?;
            let key = el.key.clone().map(hash_key);
            for s in &mut spec {
                if s.key.is_none() {
                    s.key = key;
                }
            }
            return Ok(spec);
        }
        let mut out = Vec::new();
        for child in flat {
            out.extend(lower_specs_in(child, inherited)?);
        }
        return Ok(out);
    }
    let mut spec = lower_one(el, inherited)?;
    let own = el.typography_in(inherited, &el.typo_chain());
    for child in el.flat_children() {
        spec.children.extend(lower_specs_in(child, &own)?);
    }
    Ok(vec![spec])
}
