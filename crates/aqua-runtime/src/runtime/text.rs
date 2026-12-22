use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use aqua_core::{DisplayItem, NodeId, Oklch, Point, Rect};
use aqua_text::{
    CaretAffinity, CaretPosition, LineMode, Selection, SharedRuns, StyledSpan, TextLayout,
    TextStyle, WrapMode,
};
use aqua_ui::{
    layout::ProfiledMeasurer,
    tree::{NodeKind, TextBacking, TextContent},
};

use super::frame::SceneKey;
use super::{access, Runtime, RuntimeError};

const SELECTION_FALLBACK: aqua_core::Hsla = aqua_core::Hsla {
    h: 0.6056,
    s: 0.83,
    l: 0.55,
    a: 0.35,
};

fn text_caret_position(text: &TextContent) -> Option<CaretPosition> {
    match &text.backing {
        TextBacking::Editable(editor) if editor.is_composing() => Some(CaretPosition {
            byte: editor.ime_caret(),
            affinity: CaretAffinity::Downstream,
        }),
        TextBacking::Editable(editor) => Some(editor.caret_position()),
        TextBacking::Static(_) => text.caret().map(|byte| CaretPosition {
            byte,
            affinity: CaretAffinity::Downstream,
        }),
    }
}

struct TextJob {
    node: NodeId,
    text: String,
    style: TextStyle,
    source_style: TextStyle,
    spans: Vec<StyledSpan>,
    wrap: bool,
    multiline: bool,
    masked: bool,
    overflow: Option<aqua_text::overflow::OverflowMode>,
    width: f32,
    paint_revision: u64,
}

pub(super) struct TextEntry {
    fonts_revision: u64,
    source_style: TextStyle,
    spans: Vec<StyledSpan>,
    has_background: bool,
    pub(super) run: aqua_text::RunId,
    pub(super) registry_rev: u64,
    text: String,
    paint_revision: u64,
    width_bits: u32,
    scale_bits: u32,
    pixel_wrap: bool,
    size_bits: u32,
    wrap: bool,
    line_multi: bool,
    masked: bool,
    overflow: Option<aqua_text::overflow::OverflowMode>,
    pub(super) scroll_x: f32,
    pub(super) access_runs: RefCell<Option<access::AccessRuns>>,
}

pub(super) struct CachedTextBackground {
    run: aqua_text::RunId,
    registry_rev: u64,
    origin_bits: (u32, u32),
    scale_bits: u32,
    color_profile: aqua_core::ColorProfile,
    unsubtracted: Vec<(Rect, aqua_text::SpanBackground)>,
    uses_selection_fill: bool,
    selections: Vec<Rect>,
    pub(super) items: Vec<(SceneKey, DisplayItem)>,
    pub(super) layout_dirty: bool,
    pub(super) items_dirty: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextFrontier {
    pub content_origin: Point,
    pub line_bottom: f32,
    pub block_height: f32,
}

pub struct NativeTextService {
    model: Rc<dyn aqua_ui::tree::NativeTextModel>,
    revision: Option<u64>,
    runs: SharedRuns,
    run: aqua_text::RunId,
    run_revision: u64,
    transform: aqua_core::Transform2D,
    padding: aqua_core::Insets,
    scroll_x: f32,
    scale: f32,
}

impl NativeTextService {
    pub fn selected_bounds(&self) -> Option<Rect> {
        if Some(self.model.paint_revision()?) != self.revision {
            return None;
        }
        let range = self.model.selected_bytes()?;
        let guard = self.runs.lock();
        let handle = guard.resolve(self.run)?;
        if handle.revision != self.run_revision {
            return None;
        }
        let start = handle.layout.caret_position(CaretPosition {
            byte: range.start,
            affinity: CaretAffinity::Downstream,
        })?;
        let end = handle.layout.caret_position(CaretPosition {
            byte: range.end,
            affinity: CaretAffinity::Upstream,
        })?;
        let top = self.transform.apply(Point::new(
            self.padding.left - self.scroll_x + start.x / self.scale,
            self.padding.top + start.y_top / self.scale,
        ));
        let bottom = self.transform.apply(Point::new(
            self.padding.left - self.scroll_x + end.x / self.scale,
            self.padding.top + (start.y_top + start.height) / self.scale,
        ));
        Some(Rect::from_edges(
            top.x,
            top.y,
            bottom.x.max(top.x + 1.0),
            bottom.y,
        ))
    }

    pub fn replace_utf16(&self, text: &str, selected: Option<std::ops::Range<usize>>) {
        self.model.replace_utf16(text, selected);
    }
}

pub(super) fn inline_ring(
    bounds: Rect,
    radius: f32,
    ring: &aqua_ui::tree::TextInlineRing,
    opacity: f32,
) -> Option<std::sync::Arc<aqua_core::vector::VectorPath>> {
    use aqua_core::vector::PathCommand::{Arc, Close, Line, Move};
    let inset = ring.inset;
    let (right, bottom) = (bounds.w - inset, bounds.h - inset);
    if right <= inset || bottom <= inset {
        return None;
    }
    let radius = (radius - inset).clamp(0.0, (right - inset).min(bottom - inset) / 2.0);
    let arc = |x, y| Arc {
        radii: Point::new(radius, radius),
        rotation_radians: 0.0,
        large: false,
        sweep: true,
        to: Point::new(x, y),
    };
    let stop = |percentage, mut color: aqua_core::Hsla| {
        color.a *= opacity;
        aqua_core::BackgroundStop { percentage, color }
    };
    Some(std::sync::Arc::new(aqua_core::vector::VectorPath {
        commands_local: vec![
            Move(Point::new(inset + radius, inset)),
            Line(Point::new(right - radius, inset)),
            arc(right, inset + radius),
            Line(Point::new(right, bottom - radius)),
            arc(right - radius, bottom),
            Line(Point::new(inset + radius, bottom)),
            arc(inset, bottom - radius),
            Line(Point::new(inset, inset + radius)),
            arc(inset + radius, inset),
            Close,
        ],
        origin_window_logical: bounds.origin(),
        element_transform: aqua_core::Transform2D::IDENTITY,
        style: aqua_core::vector::PathPaint::Stroke {
            width: 1.0,
            cap: aqua_core::vector::LineCap::Butt,
            join: aqua_core::vector::LineJoin::Round,
            dash: Vec::new(),
            dash_offset: 0.0,
        },
        background: aqua_core::BackgroundPaint::LinearGradient {
            angle: 180.0,
            color_space: aqua_core::GradientColorSpace::Srgb,
            stops: [stop(0.0, ring.top), stop(1.0, ring.bottom)],
        },
    }))
}

fn preedit_strokes(
    underline: aqua_core::PreeditUnderline,
    line: Rect,
    width: f32,
    field: Rect,
) -> Vec<Rect> {
    use aqua_core::PreeditUnderline;
    if !line.w.is_finite() || line.w <= 0.0 || !width.is_finite() || width <= 0.0 {
        return Vec::new();
    }
    let bottom = line.bottom();
    let stroke = |left: f32, right: f32, lift: f32, height: f32| {
        Rect::from_edges(left, bottom - lift - height, right, bottom - lift)
    };
    let repeated = |mark: f32, space: f32, height: f32, wave: f32| {
        let period = (mark + space).max(0.5);
        let start = ((field.x - line.x) / period).floor() as usize;
        let end = ((field.right().min(line.right()) - line.x) / period).ceil() as usize;
        (start..end)
            .map(|index| {
                let left = line.x + index as f32 * period;
                let lift = match index % 2 {
                    0 => 0.0,
                    _ => wave,
                };
                stroke(left, (left + mark).min(line.right()), lift, height)
            })
            .collect()
    };
    match underline {
        PreeditUnderline::None => Vec::new(),
        PreeditUnderline::Thin => vec![stroke(line.x, line.right(), 0.0, width)],
        PreeditUnderline::Thick => vec![stroke(line.x, line.right(), 0.0, width * 2.0)],
        PreeditUnderline::Dotted => repeated(width, width, width, 0.0),
        PreeditUnderline::Dashed => repeated(width * 4.0, width * 2.0, width, 0.0),
        PreeditUnderline::Squiggly => repeated(width * 2.0, 0.0, width, width),
    }
}

fn shaping_source(t: &TextContent) -> (String, bool) {
    if t.is_placeholder() {
        return (t.placeholder.clone(), false);
    }
    let source = match &t.backing {
        TextBacking::Static(m) => m.text().to_string(),
        TextBacking::Editable(e) => e.display_text(),
    };
    (source, t.password)
}

#[derive(Default)]
pub(super) struct TextState {
    pub(super) entries: HashMap<NodeId, TextEntry>,
    pub(super) nodes: HashSet<NodeId>,
    pub(super) native_paint_revisions: HashMap<NodeId, u64>,
    pub(super) backgrounds: HashMap<NodeId, CachedTextBackground>,
    pub(super) background_nodes: HashSet<NodeId>,
    pub(super) dirty_background_nodes: HashSet<NodeId>,
    pub(super) selected_background_nodes: HashSet<NodeId>,
    pub(super) background_keys_dirty: bool,
    pub(super) selection_order: Vec<SceneKey>,
    selection_background: Option<aqua_core::BackgroundPaint>,
    selection_ink: Option<aqua_core::Hsla>,
}

impl Runtime {
    pub fn text_frontier(
        &self,
        node: NodeId,
        byte: usize,
        affinity: CaretAffinity,
    ) -> Option<TextFrontier> {
        if self.disposed || self.runtime.pending() != 0 || !self.tree.command_sink().is_empty() {
            return None;
        }
        let fonts_revision = self.fonts.lock().font_revision();
        let presented = (
            self.scale.to_bits(),
            self.viewport.w.to_bits(),
            self.viewport.h.to_bits(),
            fonts_revision,
        );
        if self
            .frame
            .cached_version
            .map(|(_, scale, width, height, fonts)| (scale, width, height, fonts))
            != Some(presented)
        {
            return None;
        }
        let record = self.tree.get(node)?;
        let NodeKind::Text(text) = &record.kind else {
            return None;
        };
        let source = text.text();
        if text.is_placeholder() || byte > source.len() || !source.is_char_boundary(byte) {
            return None;
        }
        let entry = self.text.entries.get(&node)?;
        if entry.paint_revision != record.paint_rev
            || entry.scale_bits != self.scale.to_bits()
            || entry.pixel_wrap != (self.color_profile == aqua_core::ColorProfile::EncodedSrgb)
            || entry.fonts_revision != fonts_revision
        {
            return None;
        }
        let runs = self.runs.lock();
        let layout = runs
            .resolve_expected(entry.run, entry.registry_rev)
            .ok()?
            .layout;
        if byte > layout.source_len() {
            return None;
        }
        let caret = layout.caret_position(CaretPosition { byte, affinity })?;
        let height = layout.laid_out()?.size.1 / self.scale;
        let padding = self.tree.padding(node)?;
        let origin = self
            .tree
            .visual_transform(node)?
            .apply(Point::new(padding.left, padding.top));
        Some(TextFrontier {
            content_origin: origin,
            line_bottom: (caret.y_top + caret.height) / self.scale,
            block_height: height,
        })
    }

    pub fn native_text_service(&self) -> Option<NativeTextService> {
        let node = self.tree.focused()?;
        if !self.text.nodes.contains(&node) {
            return None;
        }
        let record = self.tree.get(node)?;
        let NodeKind::Text(text) = &record.kind else {
            return None;
        };
        let model = text.native_text_model.clone()?;
        model.paint_revision()?;
        let revision = if model.matches_text(text.text()) {
            self.text.native_paint_revisions.get(&node).copied()
        } else {
            None
        };
        let entry = self.text.entries.get(&node)?;
        Some(NativeTextService {
            model,
            revision,
            runs: self.runs.clone(),
            run: entry.run,
            run_revision: entry.registry_rev,
            transform: self.tree.visual_transform(node)?,
            padding: self.tree.padding(node)?,
            scroll_x: entry.scroll_x,
            scale: self.scale,
        })
    }

    #[must_use]
    pub fn ime_anchor(&self) -> Option<Rect> {
        let focused = self.tree.focused()?;
        let rec = self.tree.get(focused)?;
        let NodeKind::Text(t) = &rec.kind else {
            return None;
        };
        if !t.is_editable() {
            return None;
        }
        let caret_position = if t.external_text_input {
            let TextBacking::Editable(editor) = &t.backing else {
                return None;
            };
            CaretPosition {
                byte: editor.selection().range().start,
                affinity: CaretAffinity::Downstream,
            }
        } else {
            text_caret_position(t)?
        };
        let padding = self.tree.padding(focused)?;
        let scroll_x = self
            .text
            .entries
            .get(&focused)
            .map_or(0.0, |entry| entry.scroll_x);
        let transform = self.tree.visual_transform(focused)?;
        let entry = self.text.entries.get(&focused)?;
        let guard = self.runs.lock();
        let handle = guard.resolve(entry.run)?;
        let layout = handle.layout;
        let caret = layout.caret_position(caret_position)?;
        let start = transform.apply(Point::new(
            padding.left - scroll_x + caret.x / self.scale,
            padding.top + caret.y_top / self.scale,
        ));
        let width = if t.external_text_input {
            let TextBacking::Editable(editor) = &t.backing else {
                return None;
            };
            let end = layout.caret_position(CaretPosition {
                byte: editor.selection().range().end,
                affinity: CaretAffinity::Upstream,
            })?;
            (end.x - caret.x).max(self.scale)
        } else {
            2.0
        };
        let end = transform.apply(Point::new(
            padding.left - scroll_x + (caret.x + width) / self.scale,
            padding.top + (caret.y_top + caret.height) / self.scale,
        ));
        Some(Rect::from_edges(start.x, start.y, end.x, end.y))
    }

    pub(super) fn text_rect(&self, node: NodeId) -> Option<Rect> {
        let r = self.tree.rect(node)?;
        let mut parent = if self.tree.is_portal(node) {
            None
        } else {
            self.tree.get(node)?.parent
        };
        while let Some(id) = parent {
            let record = self.tree.get(id)?;
            if self.tree.is_portal(id) {
                break;
            }
            parent = record.parent;
        }
        let p = self.tree.padding(node)?;
        Some(Rect::from_edges(
            r.x + p.left,
            r.y + p.top,
            (r.x + r.w - p.right).max(r.x + p.left),
            (r.y + r.h - p.bottom).max(r.y + p.top),
        ))
    }

    pub(super) fn text_local_point(&self, node: NodeId, at: Point) -> Option<Point> {
        let point = aqua_ui::input::local_position(&self.tree, node, at)?;
        let padding = self.tree.padding(node)?;
        let scroll = self
            .text
            .entries
            .get(&node)
            .map_or(0.0, |entry| entry.scroll_x);
        Some(Point::new(
            (point.x - padding.left + scroll) * self.scale,
            (point.y - padding.top) * self.scale,
        ))
    }

    pub(super) fn text_world_rect(&self, node: NodeId) -> Option<Rect> {
        let rect = self.tree.rect(node)?;
        let padding = self.tree.padding(node)?;
        let transform = self.tree.visual_transform(node)?;
        let start = transform.apply(Point::new(padding.left, padding.top));
        let end = transform.apply(Point::new(
            (rect.w - padding.right).max(padding.left),
            (rect.h - padding.bottom).max(padding.top),
        ));
        Some(Rect::from_edges(start.x, start.y, end.x, end.y))
    }

    fn text_origin(&self, node: NodeId) -> Option<Point> {
        let mut origin = self.text_rect(node)?.origin();
        origin.x -= self.text.entries.get(&node).map_or(0.0, |e| e.scroll_x);
        Some(origin)
    }

    pub(super) fn update_text_scroll(&mut self) {
        let Some(node) = self.tree.focused() else {
            return;
        };
        let Some(rec) = self.tree.get(node) else {
            return;
        };
        let NodeKind::Text(t) = &rec.kind else { return };
        if !t.is_editable() || t.multiline() {
            return;
        }
        let Some(position) = text_caret_position(t) else {
            return;
        };
        let Some(rect) = self.text_rect(node) else {
            return;
        };
        let Some(entry) = self.text.entries.get_mut(&node) else {
            return;
        };
        let guard = self.runs.lock();
        let Some(run) = guard.resolve(entry.run) else {
            return;
        };
        let Some(caret) = run.layout.caret_position(position) else {
            return;
        };
        let x = caret.x / self.scale;
        let width = (rect.w - 3.0).max(1.0);
        if x < entry.scroll_x {
            entry.scroll_x = x;
        }
        if x > entry.scroll_x + width {
            entry.scroll_x = x - width;
        }
        entry.scroll_x = entry.scroll_x.max(0.0);
    }

    pub(super) fn sync_text_runs(&mut self) {
        self.sync_text_runs_for(None);
    }

    pub(super) fn sync_text_runs_for(&mut self, target: Option<NodeId>) {
        let fonts_revision = self.fonts.lock().font_revision();
        let mut live = HashSet::new();
        let mut jobs: Vec<TextJob> = Vec::new();
        let nodes = target.map_or_else(|| self.tree.traverse(), |node| vec![node]);
        for id in nodes {
            let Some(rec) = self.tree.get(id) else {
                continue;
            };
            let NodeKind::Text(t) = &rec.kind else {
                continue;
            };
            live.insert(id.raw());
            self.work.frame.text_nodes_checked += 1;
            self.tree
                .trace_work(id, aqua_ui::program::WorkStage::TextInspected);
            let width = self.text_rect(id).map(|r| r.w).unwrap_or(0.0);

            let text_scale = self.tree.text_scale();
            let multiline = t.multiline();
            if self.text.entries.get(&id).is_some_and(|entry| {
                entry.fonts_revision == fonts_revision
                    && entry.paint_revision == rec.paint_rev
                    && entry.size_bits == (t.font_size * text_scale).to_bits()
                    && entry.wrap == (t.wrap || multiline)
                    && entry.line_multi == multiline
                    && entry.masked == (t.password && !t.is_placeholder())
                    && entry.overflow == t.overflow
                    && entry.width_bits == width.to_bits()
                    && entry.scale_bits == self.scale.to_bits()
                    && entry.pixel_wrap
                        == (self.color_profile == aqua_core::ColorProfile::EncodedSrgb)
            }) {
                continue;
            }
            let (text, masked) = shaping_source(t);
            self.work.frame.text_source_bytes += text.len();
            jobs.push(TextJob {
                node: id,
                text,
                style: t.effective_text_style_scaled(text_scale),
                source_style: t.text_style.clone(),
                spans: t.shaping_spans_scaled(text_scale),
                wrap: t.wrap || multiline,
                multiline,
                masked,
                overflow: t.overflow,
                width,
                paint_revision: rec.paint_rev,
            });
        }
        for TextJob {
            node: id,
            text,
            style,
            source_style,
            spans,
            wrap,
            multiline,
            masked,
            overflow,
            width,
            paint_revision,
        } in jobs
        {
            let needs = match self.text.entries.get(&id) {
                Some(e) => {
                    e.fonts_revision != fonts_revision
                        || e.source_style != source_style
                        || e.spans != spans
                        || e.text != text
                        || e.width_bits != width.to_bits()
                        || e.scale_bits != self.scale.to_bits()
                        || e.pixel_wrap
                            != (self.color_profile == aqua_core::ColorProfile::EncodedSrgb)
                        || e.size_bits != style.size_px.to_bits()
                        || e.wrap != wrap
                        || e.line_multi != multiline
                        || e.masked != masked
                        || e.overflow != overflow
                }
                None => true,
            };
            if !needs {
                if let Some(entry) = self.text.entries.get_mut(&id) {
                    entry.paint_revision = paint_revision;
                }
                continue;
            }
            self.work.frame.text_runs_shaped += 1;
            self.tree
                .trace_work(id, aqua_ui::program::WorkStage::TextShaped);
            let build = || {
                let srgb = self.color_profile == aqua_core::ColorProfile::EncodedSrgb;
                if !masked && overflow.is_none() && wrap == multiline {
                    let measurer = ProfiledMeasurer {
                        fonts: self.fonts.clone(),
                        scale: self.scale,
                        rounded_line_height: srgb,
                        pixel_wrap: srgb,
                    };
                    if let Some(layout) = measurer.take_measured_layout(
                        &text,
                        &style,
                        &spans,
                        if wrap { Some(width.max(0.0)) } else { None },
                        multiline,
                    ) {
                        return layout;
                    }
                }
                let mut layout = TextLayout::new();
                layout.set_rounded_line_height(srgb);
                layout.set_pixel_wrap(srgb);
                match spans.is_empty() {
                    true => layout.set_text(&text, &style),
                    false => layout.set_spans(spans.clone()),
                }
                layout.set_line_mode(if multiline {
                    LineMode::Multi
                } else {
                    LineMode::Single
                });
                layout.set_wrap(if wrap { WrapMode::Word } else { WrapMode::None });
                layout.set_max_width(if wrap { Some(width.max(0.0)) } else { None });
                layout.set_scale(self.scale);
                layout.set_mask(masked.then_some('\u{2022}'));
                if let Some(mode) = overflow.filter(|_| !multiline && !masked) {
                    layout.layout_single_line_overflow(
                        &mut self.fonts.lock(),
                        width.max(0.0),
                        mode,
                    );
                } else {
                    layout.layout(&mut self.fonts.lock());
                }
                layout
            };
            let updated = self
                .text
                .entries
                .get(&id)
                .map(|e| (e.run, self.runs.lock().update(e.run, build())));
            let registry_rev = match updated {
                Some((_, Some(r))) => r,
                Some((stale, None)) => {
                    let (run, r) = self.runs.lock().insert(build());
                    if let Some(entry) = self.text.entries.get_mut(&id) {
                        debug_assert_eq!(entry.run, stale);
                        entry.run = run;
                    }
                    r
                }
                None => {
                    let has_background = spans.iter().any(|span| span.background.is_some());
                    let (run, r) = self.runs.lock().insert(build());
                    self.text.entries.insert(
                        id,
                        TextEntry {
                            fonts_revision,
                            run,
                            registry_rev: r,
                            text: text.clone(),
                            source_style: source_style.clone(),
                            spans: spans.clone(),
                            has_background,
                            paint_revision,
                            width_bits: width.to_bits(),
                            scale_bits: self.scale.to_bits(),
                            pixel_wrap: self.color_profile == aqua_core::ColorProfile::EncodedSrgb,
                            size_bits: style.size_px.to_bits(),
                            wrap,
                            line_multi: multiline,
                            masked,
                            overflow,
                            scroll_x: 0.0,
                            access_runs: RefCell::new(None),
                        },
                    );
                    r
                }
            };
            let has_background = spans.iter().any(|span| span.background.is_some());
            if let Some(entry) = self.text.entries.get_mut(&id) {
                entry.fonts_revision = fonts_revision;
                entry.registry_rev = registry_rev;
                entry.text = text;
                entry.source_style = source_style;
                entry.spans = spans;
                entry.has_background = has_background;
                entry.paint_revision = paint_revision;
                entry.width_bits = width.to_bits();
                entry.scale_bits = self.scale.to_bits();
                entry.pixel_wrap = self.color_profile == aqua_core::ColorProfile::EncodedSrgb;
                entry.size_bits = style.size_px.to_bits();
                entry.wrap = wrap;
                entry.line_multi = multiline;
                entry.masked = masked;
                entry.overflow = overflow;
            }
            self.note_text_run_shaped(id, has_background);
        }
        if target.is_some() {
            return;
        }
        let dead: Vec<NodeId> = self
            .text
            .entries
            .keys()
            .copied()
            .filter(|id| !live.contains(&id.raw()))
            .collect();
        for id in dead {
            if let Some(entry) = self.text.entries.remove(&id) {
                self.runs.lock().remove(entry.run);
            }
            self.evict_text_background(id);
        }
    }

    pub(super) fn ensure_run_for(&mut self, node: NodeId) -> (aqua_text::RunId, u64) {
        if let Some(e) = self.text.entries.get(&node) {
            return (e.run, e.registry_rev);
        }
        let text_scale = self.tree.text_scale();
        let (
            text,
            style,
            source_style,
            spans,
            wrap,
            multiline,
            masked,
            overflow,
            width,
            paint_revision,
        ) = match self.tree.get(node).and_then(|r| match &r.kind {
            NodeKind::Text(t) => {
                let style = t.effective_text_style_scaled(text_scale);
                let (display, masked) = shaping_source(t);
                Some((
                    display,
                    style,
                    t.text_style.clone(),
                    t.shaping_spans_scaled(text_scale),
                    t.wrap || t.multiline(),
                    t.multiline(),
                    masked,
                    t.overflow,
                    self.text_rect(node).map(|r| r.w).unwrap_or(0.0),
                    r.paint_rev,
                ))
            }
            _ => None,
        }) {
            Some(v) => v,
            None => return (aqua_text::RunId(0), 0),
        };
        let mut layout = TextLayout::new();
        layout.set_rounded_line_height(self.color_profile == aqua_core::ColorProfile::EncodedSrgb);
        layout.set_pixel_wrap(self.color_profile == aqua_core::ColorProfile::EncodedSrgb);
        match spans.is_empty() {
            true => layout.set_text(&text, &style),
            false => layout.set_spans(spans.clone()),
        }
        layout.set_line_mode(if multiline {
            LineMode::Multi
        } else {
            LineMode::Single
        });
        layout.set_wrap(if wrap { WrapMode::Word } else { WrapMode::None });
        layout.set_max_width(if wrap { Some(width.max(0.0)) } else { None });
        layout.set_scale(self.scale);
        layout.set_mask(masked.then_some('\u{2022}'));
        if let Some(mode) = overflow.filter(|_| !multiline && !masked) {
            layout.layout_single_line_overflow(&mut self.fonts.lock(), width.max(0.0), mode);
        } else {
            layout.layout(&mut self.fonts.lock());
        }
        let has_background = spans.iter().any(|span| span.background.is_some());
        let (run, r) = self.runs.lock().insert(layout);
        self.text.entries.insert(
            node,
            TextEntry {
                fonts_revision: self.fonts.lock().font_revision(),
                run,
                registry_rev: r,
                text,
                source_style,
                spans,
                has_background,
                paint_revision,
                width_bits: width.to_bits(),
                scale_bits: self.scale.to_bits(),
                pixel_wrap: self.color_profile == aqua_core::ColorProfile::EncodedSrgb,
                size_bits: style.size_px.to_bits(),
                wrap,
                line_multi: multiline,
                masked,
                overflow,
                scroll_x: 0.0,
                access_runs: RefCell::new(None),
            },
        );
        self.note_text_run_shaped(node, has_background);
        (run, r)
    }

    pub(super) fn rebuild_cached_background_nodes(&mut self) {
        self.text.background_nodes.clear();
        for &node in &self.text.nodes {
            if self
                .text
                .entries
                .get(&node)
                .is_some_and(|entry| entry.has_background)
            {
                self.text.background_nodes.insert(node);
                if !self.text.backgrounds.contains_key(&node) {
                    self.text.dirty_background_nodes.insert(node);
                }
            }
        }
        self.text
            .backgrounds
            .retain(|node, _| self.text.background_nodes.contains(node));
        self.text
            .dirty_background_nodes
            .retain(|node| self.text.background_nodes.contains(node));
        self.text
            .selected_background_nodes
            .retain(|node| self.text.background_nodes.contains(node));
    }

    fn note_text_run_shaped(&mut self, node: NodeId, has_background: bool) {
        if has_background {
            if self.text.nodes.contains(&node) {
                self.text.background_nodes.insert(node);
            }
            if let Some(cached) = self.text.backgrounds.get_mut(&node) {
                cached.layout_dirty = true;
                cached.items_dirty = true;
            }
            self.text.dirty_background_nodes.insert(node);
        } else {
            self.evict_text_background(node);
        }
    }

    pub(super) fn mark_background_node_dirty(&mut self, node: NodeId) {
        if let Some(cached) = self.text.backgrounds.get_mut(&node) {
            cached.layout_dirty = true;
            cached.items_dirty = true;
        }
        if self.text.background_nodes.contains(&node) || self.text.backgrounds.contains_key(&node) {
            self.text.dirty_background_nodes.insert(node);
        }
    }

    fn mark_selection_backgrounds_dirty(&mut self) {
        for (&node, cached) in &mut self.text.backgrounds {
            if cached.uses_selection_fill {
                cached.items_dirty = true;
                self.text.dirty_background_nodes.insert(node);
            }
        }
    }

    pub(super) fn evict_text_background(&mut self, node: NodeId) {
        self.text.background_nodes.remove(&node);
        self.text.dirty_background_nodes.remove(&node);
        self.text.selected_background_nodes.remove(&node);
        if let Some(removed) = self.text.backgrounds.remove(&node)
            && !removed.items.is_empty()
        {
            self.text.background_keys_dirty = true;
        }
    }

    fn build_background_items(
        node: NodeId,
        unsubtracted: &[(Rect, aqua_text::SpanBackground)],
        selections: &[Rect],
        selection_background: Option<aqua_core::BackgroundPaint>,
    ) -> Vec<(SceneKey, DisplayItem)> {
        let mut output = Vec::with_capacity(unsubtracted.len());
        for (index, &(bounds, fill_kind)) in unsubtracted.iter().enumerate() {
            let mut remaining = vec![bounds];
            for selection in selections {
                let mut next = Vec::new();
                for part in remaining {
                    let overlap = part.intersect(*selection);
                    if overlap.is_empty() {
                        next.push(part);
                    } else {
                        if overlap.x > part.x {
                            next.push(Rect::from_edges(part.x, part.y, overlap.x, part.bottom()));
                        }
                        if overlap.right() < part.right() {
                            next.push(Rect::from_edges(
                                overlap.right(),
                                part.y,
                                part.right(),
                                part.bottom(),
                            ));
                        }
                        if overlap.y > part.y {
                            next.push(Rect::from_edges(
                                overlap.x,
                                part.y,
                                overlap.right(),
                                overlap.y,
                            ));
                        }
                        if overlap.bottom() < part.bottom() {
                            next.push(Rect::from_edges(
                                overlap.x,
                                overlap.bottom(),
                                overlap.right(),
                                part.bottom(),
                            ));
                        }
                    }
                }
                remaining = next;
            }
            let fill = match fill_kind {
                aqua_text::SpanBackground::Solid([h, s, l, a]) => {
                    aqua_core::BackgroundPaint::Solid(aqua_core::Hsla { h, s, l, a })
                }
                aqua_text::SpanBackground::Selection => selection_background
                    .unwrap_or(aqua_core::BackgroundPaint::Solid(SELECTION_FALLBACK)),
            };
            for (part, bounds) in remaining.into_iter().enumerate() {
                output.push((
                    SceneKey::TextBackground {
                        node,
                        index: index as u32,
                        part: part as u32,
                    },
                    DisplayItem::BackgroundPaint {
                        bounds,
                        corners: aqua_core::CornerRadii::uniform(0.0),
                        background: fill,
                    },
                ));
            }
        }
        output
    }

    pub(super) fn sync_text_backgrounds(
        &mut self,
        full_rebuild: bool,
        selection_items: &[(SceneKey, DisplayItem)],
    ) -> Result<(Vec<NodeId>, bool), RuntimeError> {
        let mut keys_changed = self.text.background_keys_dirty;
        if self.text.background_nodes.is_empty() {
            self.text.dirty_background_nodes.clear();
            return Ok((Vec::new(), keys_changed));
        }

        let mut current_selections: HashMap<NodeId, Vec<Rect>> = HashMap::new();
        for (key, item) in selection_items {
            if let SceneKey::Selection { node, .. } = *key
                && self.text.background_nodes.contains(&node)
                && let Some(bounds) = item.bounds()
            {
                current_selections.entry(node).or_default().push(bounds);
            }
        }

        if !full_rebuild
            && self.text.dirty_background_nodes.is_empty()
            && current_selections.is_empty()
            && self.text.selected_background_nodes.is_empty()
        {
            return Ok((Vec::new(), keys_changed));
        }

        let mut worklist: Vec<NodeId> = Vec::new();
        let mut queued: HashSet<NodeId> = HashSet::new();
        let mut enqueue = |node: NodeId| {
            if queued.insert(node) {
                worklist.push(node);
            }
        };

        for &node in &self.text.dirty_background_nodes {
            if self.text.background_nodes.contains(&node) {
                enqueue(node);
            }
        }

        for (&node, rects) in &current_selections {
            let changed = self
                .text
                .backgrounds
                .get(&node)
                .is_none_or(|cached| cached.selections != *rects);
            if changed {
                if let Some(cached) = self.text.backgrounds.get_mut(&node) {
                    cached.items_dirty = true;
                }
                enqueue(node);
            }
        }

        let cleared_selections: Vec<NodeId> = self
            .text
            .selected_background_nodes
            .iter()
            .copied()
            .filter(|node| !current_selections.contains_key(node))
            .collect();
        for node in cleared_selections {
            if self.text.background_nodes.contains(&node) {
                if let Some(cached) = self.text.backgrounds.get_mut(&node) {
                    cached.items_dirty = true;
                }
                enqueue(node);
            } else {
                self.text.selected_background_nodes.remove(&node);
            }
        }

        if full_rebuild {
            let scale_bits = self.scale.to_bits();
            let color_profile = self.color_profile;
            for &node in &self.text.background_nodes {
                let Some(entry) = self.text.entries.get(&node) else {
                    continue;
                };
                let origin_bits = self
                    .text_origin(node)
                    .map(|origin| (origin.x.to_bits(), origin.y.to_bits()));
                let stale = match (self.text.backgrounds.get(&node), origin_bits) {
                    (Some(cached), Some(origin_bits)) => {
                        cached.layout_dirty
                            || cached.items_dirty
                            || cached.run != entry.run
                            || cached.registry_rev != entry.registry_rev
                            || cached.origin_bits != origin_bits
                            || cached.scale_bits != scale_bits
                            || cached.color_profile != color_profile
                    }
                    _ => true,
                };
                if stale {
                    enqueue(node);
                }
            }
        }

        if worklist.is_empty() {
            self.text.dirty_background_nodes.clear();
            return Ok((Vec::new(), keys_changed));
        }

        let scale = self.scale;
        let scale_bits = scale.to_bits();
        let color_profile = self.color_profile;
        let selection_background = self.text.selection_background;
        let mut runs_guard = None;
        let mut updated_nodes = Vec::new();

        for node in worklist {
            let Some(entry) = self.text.entries.get(&node) else {
                if let Some(removed) = self.text.backgrounds.remove(&node)
                    && !removed.items.is_empty()
                {
                    keys_changed = true;
                }
                self.text.selected_background_nodes.remove(&node);
                self.text.dirty_background_nodes.remove(&node);
                continue;
            };
            let Some(origin) = self.text_origin(node) else {
                if let Some(removed) = self.text.backgrounds.remove(&node)
                    && !removed.items.is_empty()
                {
                    keys_changed = true;
                }
                self.text.selected_background_nodes.remove(&node);
                self.text.dirty_background_nodes.remove(&node);
                continue;
            };
            let origin_bits = (origin.x.to_bits(), origin.y.to_bits());

            let needs_layout = self.text.backgrounds.get(&node).is_none_or(|cached| {
                cached.layout_dirty
                    || cached.run != entry.run
                    || cached.registry_rev != entry.registry_rev
                    || cached.origin_bits != origin_bits
                    || cached.scale_bits != scale_bits
                    || cached.color_profile != color_profile
            });

            if needs_layout {
                let runs = runs_guard.get_or_insert_with(|| self.runs.lock());
                let Some(handle) = runs.resolve(entry.run) else {
                    if let Some(removed) = self.text.backgrounds.remove(&node)
                        && !removed.items.is_empty()
                    {
                        keys_changed = true;
                    }
                    self.text.selected_background_nodes.remove(&node);
                    self.text.dirty_background_nodes.remove(&node);
                    continue;
                };
                let backgrounds = handle
                    .layout
                    .background_paints()
                    .map_err(|error| RuntimeError::Build(error.into()))?;
                if !backgrounds.is_empty() && color_profile != aqua_core::ColorProfile::EncodedSrgb
                {
                    return Err(RuntimeError::Build(
                        "HSL text backgrounds require the encoded color profile".into(),
                    ));
                }
                let mut uses_selection_fill = false;
                let unsubtracted: Vec<(Rect, aqua_text::SpanBackground)> = backgrounds
                    .into_iter()
                    .map(|background| {
                        if matches!(background.fill, aqua_text::SpanBackground::Selection) {
                            uses_selection_fill = true;
                        }
                        let r = background.bounds;
                        let bounds = Rect::from_edges(
                            origin.x + r.x / scale,
                            origin.y + r.y / scale,
                            origin.x + (r.x + r.w) / scale,
                            origin.y + (r.y + r.h) / scale,
                        );
                        (bounds, background.fill)
                    })
                    .collect();

                let selections = current_selections.remove(&node).unwrap_or_default();
                let new_items = Self::build_background_items(
                    node,
                    &unsubtracted,
                    &selections,
                    selection_background,
                );
                let had_same_keys = self.text.backgrounds.get(&node).is_some_and(|old| {
                    old.items.len() == new_items.len()
                        && old
                            .items
                            .iter()
                            .zip(&new_items)
                            .all(|((a, _), (b, _))| a == b)
                });
                if !had_same_keys
                    && !(new_items.is_empty()
                        && self
                            .text
                            .backgrounds
                            .get(&node)
                            .is_none_or(|old| old.items.is_empty()))
                {
                    keys_changed = true;
                }
                if selections.is_empty() {
                    self.text.selected_background_nodes.remove(&node);
                } else {
                    self.text.selected_background_nodes.insert(node);
                }
                self.text.backgrounds.insert(
                    node,
                    CachedTextBackground {
                        run: entry.run,
                        registry_rev: entry.registry_rev,
                        origin_bits,
                        scale_bits,
                        color_profile,
                        unsubtracted,
                        uses_selection_fill,
                        selections,
                        items: new_items,
                        layout_dirty: false,
                        items_dirty: false,
                    },
                );
                self.text.dirty_background_nodes.remove(&node);
                updated_nodes.push(node);
            } else if let Some(cached) = self.text.backgrounds.get_mut(&node) {
                let selections = current_selections.remove(&node).unwrap_or_default();
                let new_items = Self::build_background_items(
                    node,
                    &cached.unsubtracted,
                    &selections,
                    selection_background,
                );
                let same_keys = cached.items.len() == new_items.len()
                    && cached
                        .items
                        .iter()
                        .zip(&new_items)
                        .all(|((a, _), (b, _))| a == b);
                if !same_keys {
                    keys_changed = true;
                }
                if selections.is_empty() {
                    self.text.selected_background_nodes.remove(&node);
                } else {
                    self.text.selected_background_nodes.insert(node);
                }
                cached.selections = selections;
                cached.items = new_items;
                cached.items_dirty = false;
                self.text.dirty_background_nodes.remove(&node);
                updated_nodes.push(node);
            }
        }

        self.text
            .dirty_background_nodes
            .retain(|node| self.text.background_nodes.contains(node));
        Ok((updated_nodes, keys_changed))
    }

    pub fn selection_rects(&self) -> Vec<Rect> {
        self.caret_selection_items()
            .into_iter()
            .filter_map(|(key, item)| match (key, item) {
                (
                    SceneKey::Selection { node, .. },
                    DisplayItem::BackgroundPaint { bounds, .. } | DisplayItem::Rect { bounds, .. },
                ) => {
                    let laid = self.tree.rect(node)?;
                    let shown = self.tree.visual_rect(node)?;
                    let (dx, dy) = (shown.x - laid.x, shown.y - laid.y);
                    Some(Rect::from_edges(
                        bounds.x + dx,
                        bounds.y + dy,
                        bounds.x + bounds.w + dx,
                        bounds.y + bounds.h + dy,
                    ))
                }
                _ => None,
            })
            .collect()
    }

    pub(super) fn caret_selection_items(&self) -> Vec<(SceneKey, DisplayItem)> {
        let mut nodes = self.interaction.selected_nodes.clone();
        if let Some(node) = self.tree.focused()
            && !nodes.contains(&node)
        {
            nodes.push(node);
        }
        let items: Vec<_> = nodes
            .into_iter()
            .flat_map(|node| self.text_selection_items(node))
            .collect();
        let whole = items
            .iter()
            .filter_map(|(key, item)| match (key, item) {
                (SceneKey::Selection { .. }, DisplayItem::BackgroundPaint { bounds, .. }) => {
                    Some(*bounds)
                }
                _ => None,
            })
            .reduce(Rect::union);
        let Some(whole) = whole else {
            return items;
        };
        items
            .into_iter()
            .map(|(key, item)| match (key, item) {
                (
                    SceneKey::Selection { .. },
                    DisplayItem::BackgroundPaint {
                        bounds,
                        corners,
                        background,
                    },
                ) => (
                    key,
                    DisplayItem::BackgroundPaint {
                        bounds,
                        corners,
                        background: background.slice(whole, bounds),
                    },
                ),
                other => other,
            })
            .collect()
    }

    fn text_selection_items(&self, focused: NodeId) -> Vec<(SceneKey, DisplayItem)> {
        if !self.text_node_allowed(focused) {
            return Vec::new();
        }
        let mut opacity = 1.0;
        let mut ancestor = Some(focused);
        while let Some(node) = ancestor {
            opacity *= self
                .tree
                .paint(node)
                .and_then(|p| p.opacity)
                .unwrap_or(1.0)
                .clamp(0.0, 1.0);
            ancestor = self.tree.get(node).and_then(|r| r.parent);
        }
        if opacity == 0.0 {
            return Vec::new();
        }
        let (text, field, origin, editable, selection, caret_byte, composition) =
            match self.tree.get(focused).and_then(|r| match &r.kind {
                NodeKind::Text(t) => Some(t),
                _ => None,
            }) {
                Some(t) => {
                    let Some(rect) = self.tree.rect(focused) else {
                        return Vec::new();
                    };
                    let Some(origin) = self.text_origin(focused) else {
                        return Vec::new();
                    };
                    let selection = match &t.backing {
                        TextBacking::Static(_) => t.selection,
                        TextBacking::Editable(e) => {
                            let s = e.selection();
                            (s.anchor != s.caret).then_some(s)
                        }
                    };
                    let composition = match &t.backing {
                        TextBacking::Editable(e) => e.composition_clauses(),
                        TextBacking::Static(_) => Vec::new(),
                    };
                    (
                        t,
                        rect,
                        origin,
                        t.is_editable(),
                        selection,
                        text_caret_position(t),
                        composition,
                    )
                }
                None => return Vec::new(),
            };
        let appearance = text.text_appearance;
        let hsl_appearance = text.hsl_text_appearance;
        let paint = |bounds, fill, source| match source {
            Some(color) => DisplayItem::BackgroundPaint {
                bounds,
                corners: aqua_core::CornerRadii::uniform(0.0),
                background: aqua_core::BackgroundPaint::Solid(color),
            },
            None => DisplayItem::Rect {
                bounds,
                radius: 0.0,
                fill,
                border_width: 0.0,
                border_color: Oklch::TRANSPARENT,
                shadow: None,
            },
        };
        let Some(entry) = self.text.entries.get(&focused) else {
            return Vec::new();
        };
        let guard = self.runs.lock();
        let Some(handle) = guard.resolve(entry.run) else {
            return Vec::new();
        };
        let layout = handle.layout;
        let mut out = Vec::new();
        let mut inked = None;
        if let Some(sel @ Selection { .. }) = selection {
            let (a, b) = (sel.anchor.min(sel.caret), sel.anchor.max(sel.caret));
            inked = self
                .text
                .selection_ink
                .filter(|_| a < b)
                .map(|ink| aqua_core::scene::HslaTextSelection { bytes: a..b, ink });
            let fill = appearance
                .map(|appearance| appearance.selection)
                .unwrap_or_else(|| {
                    Oklch::from_hex("#2f6feb")
                        .map(|c| Oklch { alpha: 0.35, ..c })
                        .unwrap_or(Oklch {
                            l: 0.55,
                            c: 0.12,
                            h: 260.0,
                            alpha: 0.35,
                        })
                });
            let background = hsl_appearance
                .map(|appearance| appearance.selection)
                .or(self.text.selection_background);
            for (i, r) in layout.selection_rects(a..b).into_iter().enumerate() {
                let bounds = Rect::from_edges(
                    origin.x + r.x / self.scale,
                    origin.y + r.y / self.scale,
                    origin.x + (r.x + r.w) / self.scale,
                    origin.y + (r.y + r.h) / self.scale,
                );
                out.push((
                    SceneKey::Selection {
                        node: focused,
                        index: i as u32,
                    },
                    match background {
                        Some(background) => DisplayItem::BackgroundPaint {
                            bounds,
                            corners: aqua_core::CornerRadii::uniform(0.0),
                            background,
                        },
                        None => paint(bounds, fill, None),
                    },
                ));
            }
        }
        if let Some(range) = self
            .tree
            .link_focus()
            .filter(|(node, _)| *node == focused)
            .and_then(|(_, index)| text.interaction_ranges.get(index))
            .map(|range| range.range.clone())
        {
            let ring = self
                .tree
                .paint(focused)
                .map_or(aqua_ui::style::FocusRing::Auto, |paint| paint.focus_ring);
            let indicator = match ring {
                aqua_ui::style::FocusRing::None => None,
                aqua_ui::style::FocusRing::Custom(ring) => Some(ring),
                aqua_ui::style::FocusRing::Auto => Some(self.tree.control_theme().focus_ring()),
            };
            if let Some(ring) = indicator {
                let width = ring.width;
                let color = ring.color;
                for (i, r) in layout.selection_rects(range).into_iter().enumerate() {
                    out.push((
                        SceneKey::LinkFocus {
                            node: focused,
                            index: i as u32,
                        },
                        DisplayItem::Rect {
                            bounds: Rect::from_edges(
                                origin.x + r.x / self.scale - width,
                                origin.y + r.y / self.scale,
                                origin.x + (r.x + r.w) / self.scale + width,
                                origin.y + (r.y + r.h) / self.scale,
                            ),
                            radius: width,
                            fill: Oklch::TRANSPARENT,
                            border_width: width,
                            border_color: color,
                            shadow: None,
                        },
                    ));
                }
            }
        }
        if !composition.is_empty() {
            let underline = appearance.map_or(Oklch::oklch(0.72, 0.14, 95.0, 1.0), |appearance| {
                appearance.ime_underline
            });
            let width = hsl_appearance.map_or_else(
                || {
                    appearance.map_or(2.0 / self.scale, |appearance| {
                        appearance.ime_underline_width
                    })
                },
                |appearance| appearance.ime_underline_width,
            );
            let last = composition.len() - 1;
            composition
                .iter()
                .enumerate()
                .flat_map(|(index, clause)| {
                    let gap = match index == last {
                        true => 0.0,
                        false => 1.0 / self.scale,
                    };
                    layout
                        .selection_rects(clause.range.clone())
                        .into_iter()
                        .flat_map(move |r| {
                            preedit_strokes(
                                clause.underline,
                                Rect::from_edges(
                                    origin.x + r.x / self.scale,
                                    origin.y + r.y / self.scale,
                                    origin.x + (r.x + r.w) / self.scale - gap,
                                    origin.y + (r.y + r.h) / self.scale,
                                ),
                                width,
                                field,
                            )
                        })
                })
                .enumerate()
                .for_each(|(i, bounds)| {
                    out.push((
                        SceneKey::ImeUnderline {
                            node: focused,
                            index: i as u32,
                        },
                        paint(
                            bounds,
                            underline,
                            hsl_appearance.map(|appearance| appearance.ime_underline),
                        ),
                    ));
                });
        }
        if editable
            && let Some(position) = caret_byte
            && let Some(c) = layout.caret_position(position)
        {
            out.push((
                SceneKey::Caret { node: focused },
                paint(
                    Rect::from_edges(
                        origin.x + c.x / self.scale,
                        origin.y + c.y_top / self.scale,
                        origin.x
                            + (c.x
                                + hsl_appearance.map_or_else(
                                    || {
                                        appearance.map_or(1.5, |appearance| {
                                            appearance.caret_width * self.scale
                                        })
                                    },
                                    |appearance| appearance.caret_width * self.scale,
                                ))
                                / self.scale,
                        origin.y + (c.y_top + c.height) / self.scale,
                    ),
                    appearance.map_or(Oklch::WHITE, |appearance| appearance.caret),
                    hsl_appearance.map(|appearance| appearance.caret),
                ),
            ));
        }
        if !out.is_empty()
            && let Some(bounds) = self.text_rect(focused)
        {
            out.insert(
                0,
                (
                    SceneKey::CaretClipStart { node: focused },
                    if hsl_appearance.is_some() {
                        DisplayItem::PushContentMask { bounds }
                    } else {
                        DisplayItem::PushClip {
                            bounds,
                            radius: 0.0,
                        }
                    },
                ),
            );
            out.push((
                SceneKey::CaretClipEnd { node: focused },
                DisplayItem::PopClip,
            ));
        }
        if !out.is_empty() && opacity != 1.0 {
            out.insert(
                0,
                (
                    SceneKey::CaretOpacityStart { node: focused },
                    DisplayItem::PushOpacity(opacity),
                ),
            );
            out.push((
                SceneKey::CaretOpacityEnd { node: focused },
                DisplayItem::PopOpacity,
            ));
        }
        if let Some(selection) = inked {
            out.insert(
                0,
                (
                    SceneKey::SelectionInkStart { node: focused },
                    DisplayItem::PushHslaTextSelection(selection),
                ),
            );
            out.push((
                SceneKey::SelectionInkEnd { node: focused },
                DisplayItem::PopHslaTextSelection,
            ));
        }
        out
    }

    #[must_use]
    pub fn text_run_count(&self) -> usize {
        self.text.entries.len()
    }

    pub fn set_selection_background(&mut self, background: Option<aqua_core::BackgroundPaint>) {
        if self.text.selection_background != background {
            self.text.selection_background = background;
            self.mark_selection_backgrounds_dirty();
        }
    }

    pub fn set_selection_ink(&mut self, ink: Option<aqua_core::Hsla>) {
        self.text.selection_ink = ink;
    }
}

#[cfg(test)]
mod style_decoration_tests {
    use super::*;
    use aqua_text::SharedFonts;
    use aqua_ui::element::ui::{Container, Text as UiText};
    use aqua_ui::style::{px, Style};

    #[test]
    fn caret_respects_own_and_ancestor_style_opacity() {
        let mut app = Runtime::new(SharedFonts::new(), SharedRuns::new());
        app.mount(|_| {
            Container::new()
                .style(Style::new().opacity(0.5))
                .child(
                    UiText::builder()
                        .arg("draft")
                        .editable(true)
                        .style(Style::new().width(px(120.0)).height(px(40.0)).opacity(0.5))
                        .build(),
                )
                .build()
        })
        .unwrap();
        app.set_viewport(300.0, 200.0, 1.0);
        app.build_frame().unwrap();
        let root = app.tree.root().unwrap();
        let field = app.tree.get(root).unwrap().children[0];
        app.tree.set_focused(Some(field));
        let items = app.caret_selection_items();
        assert!(matches!(items.first(), Some((_, DisplayItem::PushOpacity(o))) if *o == 0.25));
        assert!(matches!(items.last(), Some((_, DisplayItem::PopOpacity))));
        let mut paint = app.tree.paint(root).unwrap();
        paint.opacity = Some(0.0);
        app.tree.set_paint(root, paint);
        assert!(app.caret_selection_items().is_empty());
    }

    #[test]
    fn a_wrapped_selection_shares_one_gradient_and_inks_only_its_text() {
        let text = "alpha beta gamma delta epsilon zeta";
        let mut app = Runtime::new(SharedFonts::new(), SharedRuns::new());
        app.mount(|_| {
            Container::new()
                .child(
                    UiText::builder()
                        .arg(text)
                        .selectable(true)
                        .wrap(true)
                        .style(Style::new().width(px(60.0)))
                        .build(),
                )
                .build()
        })
        .unwrap();
        app.set_viewport(300.0, 200.0, 1.0);
        let stop = |percentage, l| aqua_core::BackgroundStop {
            percentage,
            color: aqua_core::Hsla {
                h: 0.6,
                s: 0.5,
                l,
                a: 1.0,
            },
        };
        app.set_selection_background(Some(aqua_core::BackgroundPaint::LinearGradient {
            angle: 180.0,
            color_space: aqua_core::GradientColorSpace::Srgb,
            stops: [stop(0.0, 0.2), stop(1.0, 0.6)],
        }));
        let ink = aqua_core::Hsla {
            h: 0.0,
            s: 0.0,
            l: 1.0,
            a: 1.0,
        };
        app.set_selection_ink(Some(ink));
        app.build_frame().unwrap();
        let root = app.tree.root().unwrap();
        let label = app.tree.get(root).unwrap().children[0];
        app.apply_access_selection(label, label, 0, text.chars().count());
        app.build_frame().unwrap();
        let lines: Vec<_> = app
            .caret_selection_items()
            .into_iter()
            .filter_map(|(key, item)| match (key, item) {
                (
                    SceneKey::Selection { .. },
                    DisplayItem::BackgroundPaint {
                        bounds,
                        background: aqua_core::BackgroundPaint::LinearGradient { stops, .. },
                        ..
                    },
                ) => Some((bounds, stops)),
                _ => None,
            })
            .collect();
        assert!(lines.len() > 1);
        let whole = lines
            .iter()
            .map(|(bounds, _)| *bounds)
            .reduce(Rect::union)
            .unwrap();
        for (bounds, stops) in &lines {
            let at = |y: f32| (y - bounds.y) / bounds.h;
            assert!((stops[0].percentage - at(whole.y)).abs() < 1.0e-4);
            assert!((stops[1].percentage - at(whole.bottom())).abs() < 1.0e-4);
        }
        let order: Vec<_> = app
            .frame
            .scene
            .ordered()
            .filter_map(|(_, item)| match item {
                DisplayItem::PushHslaTextSelection(selection) => {
                    assert_eq!(selection.bytes, 0..text.len());
                    assert_eq!(selection.ink, ink);
                    Some("ink")
                }
                DisplayItem::Text { .. } => Some("text"),
                DisplayItem::PopHslaTextSelection => Some("end"),
                _ => None,
            })
            .collect();
        assert_eq!(order, ["ink", "text", "end"]);
        let mut open = Vec::new();
        for (_, item) in app.frame.scene.ordered() {
            match item {
                DisplayItem::PushClip { .. } | DisplayItem::PushContentMask { .. } => {
                    open.push("clip");
                }
                DisplayItem::PushHslaTextSelection(_) => open.push("ink"),
                DisplayItem::PushOpacity(_) => open.push("opacity"),
                DisplayItem::PopClip => assert_eq!(open.pop(), Some("clip")),
                DisplayItem::PopHslaTextSelection => assert_eq!(open.pop(), Some("ink")),
                DisplayItem::PopOpacity => assert_eq!(open.pop(), Some("opacity")),
                _ => {}
            }
        }
        assert!(open.is_empty());
    }
}
