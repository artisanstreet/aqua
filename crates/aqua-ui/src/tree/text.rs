use aqua_core::{EditingConventions, NodeId, Size};
use aqua_text::{StyledSpan, TextStyle};
use taffy::{AvailableSpace, LayoutInput};

use super::{NodeKind, UiTree};
use crate::incremental::TextIndex;
use crate::layout::{ProfiledMeasurer, TextMeasurer};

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

pub(super) fn leaf_measure<'a>(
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

pub(crate) struct TextState {
    pub(super) scale: f32,
    pub(super) editing: EditingConventions,
    pub(super) index: TextIndex,
    pub(crate) shaping_profile: Option<ProfiledMeasurer>,
    pub(super) follow_caret_queue: Vec<NodeId>,
}

impl Default for TextState {
    fn default() -> Self {
        Self {
            scale: 1.0,
            editing: EditingConventions::Pc,
            index: TextIndex::default(),
            shaping_profile: None,
            follow_caret_queue: Vec::new(),
        }
    }
}

impl UiTree {
    #[must_use]
    pub fn editing_conventions(&self) -> aqua_core::EditingConventions {
        self.text.editing
    }

    pub fn set_editing_conventions(&mut self, conventions: aqua_core::EditingConventions) {
        self.text.editing = conventions;
    }

    pub fn take_follow_caret_nodes(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.text.follow_caret_queue)
    }

    pub fn requeue_follow_caret(&mut self, node: NodeId) {
        self.text.follow_caret_queue.push(node);
    }

    pub(crate) fn text_viewport(&self, id: NodeId) -> Option<Size> {
        let bounds = self.rect(id)?;
        let node = self.layout.tmap.get(&id.raw())?;
        let padding = self
            .layout
            .taffy
            .layout(*node)
            .unwrap_or_else(|error| {
                panic!("invariant: missing layout for text node {id:?}: {error}")
            })
            .padding;
        let scale = self.layout.pixel_scale.unwrap_or(1.0);
        Some(Size::new(
            (bounds.w - (padding.left + padding.right) / scale).max(0.0),
            (bounds.h - (padding.top + padding.bottom) / scale).max(0.0),
        ))
    }

    #[must_use]
    pub fn text_scale(&self) -> f32 {
        self.text.scale
    }

    pub fn set_text_scale(&mut self, scale: f32) -> bool {
        let next = if scale.is_finite() && scale > 0.0 {
            scale.clamp(0.5, 4.0)
        } else {
            1.0
        };
        if (self.text.scale - next).abs() < f32::EPSILON {
            return false;
        }
        self.text.scale = next;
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
        let Some(&t) = self.layout.tmap.get(&id.raw()) else {
            return false;
        };
        let Some(rec) = self.nodes.get(id.raw()) else {
            return false;
        };
        let NodeKind::Text(ref tc) = rec.kind else {
            return false;
        };
        let text_scale = self.text.scale;
        if let Some(ctx) = self.layout.taffy.get_node_context_mut(t) {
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
        let Some(&t) = self.layout.tmap.get(&id.raw()) else {
            return false;
        };
        let text_scale = self.text.scale;
        let unchanged = match (
            self.nodes.get(id.raw()).map(|rec| &rec.kind),
            self.layout
                .taffy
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

    fn refresh_text_index(&mut self) {
        for node in std::mem::take(&mut self.text.index.candidates) {
            let (viewport, selection) = match self.get(node).map(|record| &record.kind) {
                Some(NodeKind::Text(text)) => (
                    text.viewport_scroll_max.is_some(),
                    text.selection_source.is_some(),
                ),
                _ => (false, false),
            };
            if viewport || self.text.index.viewport.contains(&node) {
                self.text.index.revision = self.text.index.revision.wrapping_add(1);
            }
            match viewport {
                true => {
                    self.text.index.viewport.insert(node);
                }
                false => {
                    self.text.index.viewport.remove(&node);
                }
            }
            if selection || self.text.index.selection.contains(&node) {
                self.text.index.selection_changes.insert(node);
            }
            match selection {
                true => {
                    self.text.index.selection.insert(node);
                }
                false => {
                    self.text.index.selection.remove(&node);
                }
            }
        }
    }

    pub fn viewport_cap_nodes(&mut self) -> (u64, Vec<NodeId>) {
        self.refresh_text_index();
        (
            self.text.index.revision,
            self.text.index.viewport.iter().copied().collect(),
        )
    }

    pub fn selection_binding_nodes(&mut self, reset: bool) -> Vec<NodeId> {
        self.refresh_text_index();
        let mut nodes = std::mem::take(&mut self.text.index.selection_changes);
        if reset {
            nodes.extend(self.text.index.selection.iter().copied());
        }
        nodes.into_iter().collect()
    }

    pub(super) fn run_id_for(&self, id: NodeId) -> u64 {
        // Stable per node: index + generation folded into one u64.
        // NOTE: interim scheme until the text RunRegistry mints runs; the
        // revision contract (bump on every content change) already holds.
        ((id.raw().index as u64) << 32) | id.raw().generation as u64
    }
}
