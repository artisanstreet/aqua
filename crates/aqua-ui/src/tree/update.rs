use std::rc::Rc;

use aqua_core::{NodeId, Oklch};
use aqua_text::{Selection, TextEditor};

use super::content::set_fill_slot;
use super::timeline::TimelineRun;
use super::{
    valid_text_opacity, FillMutation, LeafText, NodeKind, NodeSpec, TextBacking, TextContent,
    UiTree,
};
use crate::style::{LayoutStyle, Paint};

impl UiTree {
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

    pub fn set_hit_test_excluded(&mut self, node: NodeId, excluded: bool) {
        if let Some(record) = self.nodes.get_mut(node.raw())
            && record.hit_test_excluded != excluded
        {
            record.hit_test_excluded = excluded;
            self.scene.last_hit.take();
        }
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
        let before = self.dirty.content_version;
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
                self.topology.key_index.get_mut().take();
            }
            self.topology.structure_epoch += 1;
            let mut next = spec.control;
            if let (Some(next), Some(previous)) = (&mut next, &rec.control) {
                next.preserve(previous);
            }
            rec.control = next;
        }
        self.finish_refresh(id, spec.origin, before);
        self.count_work(|work| work.keys_read += spec.keys_read as usize);
        if managed {
            // Window-managed: children and scroll stay with the driver.
            return;
        }
        // Recurse into children (keyed at every level).
        self.sync_children(id, spec.children);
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
            self.timeline.runs.remove(&id);
            return self.write_paint(id, paint);
        };
        match self.timeline.runs.get_mut(&id) {
            Some(run) if run.timeline == timeline => {
                if run.rest == paint {
                    return false;
                }
                run.rest = paint;
            }
            _ => {
                self.timeline.runs.insert(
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

    pub(super) fn write_paint(&mut self, id: NodeId, paint: Paint) -> bool {
        self.timeline.motion_declared |= paint.motion.is_some();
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
        let own_only = self.dirty.paint_coverage == crate::incremental::PaintCoverage::Sparse && {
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
            self.layout.pixel_scale.is_some() && border(&current) != border(&paint);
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

    pub fn set_fill(&mut self, id: NodeId, fill: Option<Oklch>) -> bool {
        let Some(record) = self.nodes.get_mut(id.raw()) else {
            return false;
        };
        let change = record.fill_change(fill);
        if matches!(change, FillMutation::Unchanged) {
            return false;
        }
        self.dirty.content_version += 1;
        record.paint_rev = self.dirty.content_version;
        record.dirty_paint = true;
        match (change, fill) {
            (FillMutation::Plain, Some(fill))
                if self.dirty.non_fill_version <= self.dirty.fill_base =>
            {
                self.dirty
                    .fill_changes
                    .push(aqua_core::FillPatch { node: id, fill });
            }
            (FillMutation::Plain, _) => {}
            _ => self.invalidate_fill_changes(),
        }
        true
    }

    pub(crate) fn set_fills(&mut self, nodes: &[NodeId], colors: &[Oklch]) {
        let revision = self.dirty.content_version + 1;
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
                FillMutation::Plain if self.dirty.non_fill_version <= self.dirty.fill_base => {
                    self.dirty
                        .fill_changes
                        .push(aqua_core::FillPatch { node: id, fill });
                }
                FillMutation::Plain => {}
                _ => other = true,
            }
        }
        if changed {
            self.dirty.content_version = revision;
            if other {
                self.invalidate_fill_changes();
            }
        }
    }

    pub(crate) fn set_srgba_fills(&mut self, nodes: &[NodeId], colors: &[aqua_core::Srgba8]) {
        let revision = self.dirty.content_version + 1;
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
                if self.dirty.non_fill_version <= self.dirty.fill_base {
                    self.dirty
                        .srgba_changes
                        .push(aqua_core::SrgbaFillPatch { node: id, fill });
                }
            } else {
                other = true;
            }
        }
        if changed {
            self.dirty.content_version = revision;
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
        origin: aqua_reactive::Origin,
    ) {
        let before = self.dirty.content_version;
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
        self.finish_refresh(id, origin, before);
    }

    pub fn set_style(&mut self, id: NodeId, style: LayoutStyle) -> bool {
        let Some(&t) = self.layout.tmap.get(&id.raw()) else {
            return false;
        };
        if self
            .nodes
            .get(id.raw())
            .is_some_and(|rec| rec.style == style)
        {
            return true;
        }
        if self.layout.boundaries.contains(&id) {
            self.require_full_layout(crate::incremental::FullLayout::BoundaryResized);
        }
        self.layout
            .taffy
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
        let Some(&t) = self.layout.tmap.get(&id.raw()) else {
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
        let text_scale = self.text.scale;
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
        if let Some(ctx) = self.layout.taffy.get_node_context_mut(t) {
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
        let conventions = self.text.editing;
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

    pub fn set_bound_text_color(&mut self, node: NodeId, color: Oklch) -> bool {
        if !self
            .get(node)
            .is_some_and(|record| matches!(record.kind, NodeKind::Text(_)))
        {
            return false;
        }
        let before = self.dirty.content_version;
        self.apply_bound_color(node, color);
        self.dirty.content_version != before
    }
}
