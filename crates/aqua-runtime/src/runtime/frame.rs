use std::collections::{HashMap, HashSet};

use aqua_core::{DisplayItem, NodeId, Oklch, Point, Rect, Size, TextRun};
use aqua_protocol::probe::{self, Phase};
use aqua_scene::Scene;
use aqua_text::{CaretAffinity, CaretPosition};
use aqua_ui::{layout::ProfiledMeasurer, motion::Seconds, tree::NodeKind};

use super::text::inline_ring;
use super::{FrameWork, Runtime, RuntimeError};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum SceneKey {
    Tree { node: NodeId, op: u32 },
    TextDecoration { node: NodeId, index: u32 },
    TextBackground { node: NodeId, index: u32, part: u32 },
    TextInlineGlyph { node: NodeId, index: u32 },
    TextInlinePaint { node: NodeId, index: u32, part: u8 },
    Caret { node: NodeId },
    Selection { node: NodeId, index: u32 },
    LinkFocus { node: NodeId, index: u32 },
    SelectionInkStart { node: NodeId },
    SelectionInkEnd { node: NodeId },
    ImeUnderline { node: NodeId, index: u32 },
    TextClipStart { node: NodeId },
    TextClipEnd { node: NodeId },
    CaretClipStart { node: NodeId },
    CaretClipEnd { node: NodeId },
    CaretOpacityStart { node: NodeId },
    CaretOpacityEnd { node: NodeId },
    ScrollOffset { node: NodeId },
    ScrollContentStart { node: NodeId },
    ScrollContentEnd { node: NodeId },
    PortalStart { node: NodeId, slot: u8 },
    PortalEnd { node: NodeId, slot: u8 },
}

impl SceneKey {
    pub(super) fn node(self) -> NodeId {
        match self {
            Self::Tree { node, .. }
            | Self::TextDecoration { node, .. }
            | Self::TextBackground { node, .. }
            | Self::TextInlineGlyph { node, .. }
            | Self::TextInlinePaint { node, .. }
            | Self::Caret { node }
            | Self::Selection { node, .. }
            | Self::LinkFocus { node, .. }
            | Self::SelectionInkStart { node }
            | Self::SelectionInkEnd { node }
            | Self::ImeUnderline { node, .. }
            | Self::TextClipStart { node }
            | Self::TextClipEnd { node }
            | Self::CaretClipStart { node }
            | Self::CaretClipEnd { node }
            | Self::CaretOpacityStart { node }
            | Self::CaretOpacityEnd { node }
            | Self::ScrollOffset { node }
            | Self::ScrollContentStart { node }
            | Self::ScrollContentEnd { node }
            | Self::PortalStart { node, .. }
            | Self::PortalEnd { node, .. } => node,
        }
    }

    pub(super) fn wraps_motion(self) -> bool {
        matches!(
            self,
            Self::ScrollContentStart { .. }
                | Self::ScrollContentEnd { .. }
                | Self::PortalStart { .. }
                | Self::PortalEnd { .. }
        )
    }
}

type ViewportCap = (NodeId, f32, f32);

#[derive(Default)]
pub(super) struct FrameState {
    pub(super) scene: Scene,
    pub(super) scene_map: HashMap<SceneKey, NodeId>,
    pub(super) scene_order: Vec<(SceneKey, NodeId)>,
    pub(super) cached_scene: Vec<(SceneKey, DisplayItem)>,
    pub(super) scene_structure: Option<u64>,
    pub(super) cached_version: Option<(u64, u32, u32, u32, u64)>,
    pub(super) patched_topology: bool,
    pub(super) scroll_revision: u64,
    viewport_caps: Option<(u64, Vec<ViewportCap>)>,
    pub(super) last_build_error: Option<String>,
}

impl Runtime {
    pub fn layout(&mut self) -> Result<(), String> {
        let before = self.tree.layout_work();
        let (cap_revision, cap_nodes) = self.tree.viewport_cap_nodes();
        let epoch = self.tree.structure_epoch().wrapping_add(cap_revision);
        if self.frame.viewport_caps.as_ref().map(|(cached, _)| *cached) != Some(epoch) {
            let scan: Vec<_> = cap_nodes
                .into_iter()
                .filter_map(|node| {
                    let record = self.tree.get(node)?;
                    let NodeKind::Text(text) = &record.kind else {
                        return None;
                    };
                    let (share, minimum) = text.viewport_scroll_max?;
                    if !share.is_finite() || !minimum.is_finite() || share < 0.0 || minimum < 0.0 {
                        return None;
                    }
                    let mut parent = record.parent;
                    while let Some(id) = parent {
                        let ancestor = self.tree.get(id)?;
                        if matches!(ancestor.kind, NodeKind::Scroll(_)) {
                            return Some((id, share, minimum));
                        }
                        parent = ancestor.parent;
                    }
                    None
                })
                .collect();
            self.frame.viewport_caps = Some((epoch, scan));
        }
        let viewport_caps: Vec<_> = self
            .frame
            .viewport_caps
            .as_ref()
            .map(|(_, caps)| caps.as_slice())
            .unwrap_or_default()
            .iter()
            .map(|(id, share, minimum)| (*id, (self.viewport.h * share).max(*minimum)))
            .collect();
        for (node, max_height) in viewport_caps {
            if let Some(record) = self.tree.get(node) {
                let mut style = record.style.clone();
                let next = aqua_ui::style::Length::Px(max_height);
                if style.max_height != next {
                    style.max_height = next;
                    self.tree.set_style(node, style);
                }
            }
        }
        self.refresh_reactive_popups()?;
        let measurer = ProfiledMeasurer {
            fonts: self.fonts.clone(),
            scale: self.scale,
            rounded_line_height: self.color_profile == aqua_core::ColorProfile::EncodedSrgb,
            pixel_wrap: self.color_profile == aqua_core::ColorProfile::EncodedSrgb,
        };
        let viewport = Size::new(self.viewport.w, self.viewport.h);
        if let Some(view) = self.content.view.as_mut() {
            let interaction = &mut self.interaction;
            view.compute_layout_with_row_registration(
                &mut self.tree,
                viewport,
                &measurer,
                &mut |sources| interaction.register_collection_sources(sources),
            )?
        } else {
            self.tree.compute_layout(viewport, &measurer)?
        }
        for popup in self.overlays.bound_popups.values_mut() {
            let interaction = &mut self.interaction;
            popup.view.compute_layout_with_row_registration(
                &mut self.tree,
                viewport,
                &measurer,
                &mut |sources| interaction.register_collection_sources(sources),
            )?;
        }
        let after = self.tree.layout_work();
        self.work.frame.layouts += after.passes - before.passes;
        self.work.frame.layout_nodes_measured += after.measured - before.measured;
        self.work.frame.layout_nodes_committed += after.committed - before.committed;
        self.work.frame.region_layouts += after.regions - before.regions;
        Ok(())
    }

    pub fn build_frame(&mut self) -> Result<Option<Seconds>, RuntimeError> {
        self.tree.take_visited();
        self.tree.take_layout_visited();
        let built = self.build_frame_inner();
        self.work.frame.tree_nodes_visited = self.tree.take_visited();
        self.work.frame.layout_nodes_visited = self.tree.take_layout_visited();
        self.report_work();
        let now = self.clock;
        if self.work.footprint_report.is_some_and(|next| now >= next) {
            self.work.footprint_report = Some(now + 1.0);
            self.work
                .diagnostics
                .push(format!("aqua-tree-footprint: {:?}", self.tree.footprint()));
        }
        let work = self.work.frame;
        if let Some(line) = self
            .work
            .window
            .as_mut()
            .and_then(|window| window.record(now, work))
        {
            self.work.diagnostics.push(line);
        }
        self.frame.last_build_error = built.as_ref().err().map(ToString::to_string);
        built
    }

    fn build_frame_inner(&mut self) -> Result<Option<Seconds>, RuntimeError> {
        if self.disposed {
            return Err(RuntimeError::Disposed);
        }
        self.work.frame = FrameWork::default();
        self.frame.patched_topology = false;
        {
            let _span = probe::span(Phase::Reactive);
            self.runtime.flush();
        }
        self.drain_structural()?;
        self.process_control_requests();
        if self.host.begin_popup_exits(self.clock) {
            self.frame.cached_version = None;
        }
        let fonts_revision = self.fonts.lock().font_revision();
        if self
            .frame
            .cached_version
            .is_some_and(|version| version.4 != fonts_revision)
        {
            for node in self.tree.traverse() {
                self.tree.sync_text_leaf(node);
            }
        }
        {
            let _span = probe::span(Phase::Layout);
            self.layout().map_err(RuntimeError::Build)?;
        }
        aqua_core::checkpoint::reach();
        if self.advance_text_selection() | self.lift_scroll() {
            let _span = probe::span(Phase::Layout);
            self.layout().map_err(RuntimeError::Build)?;
            if let Some(view) = self.content.view.as_mut() {
                view.observe_collection_scrolls(&self.tree);
            }
        }
        self.follow_external_text_carets();
        self.host.reanchor_all(&mut self.tree);
        self.reconcile_motion();
        let reduced = self.host.motion().reduced_motion() == aqua_ui::motion::ReducedMotion::Reduce;
        let timelines = self.tree.advance_timelines(self.clock, reduced);
        if let Some(line) = self.work.paint_rebuilds.frame() {
            self.work.diagnostics.push(line);
        }
        let version = (
            self.tree.scene_version(),
            self.scale.to_bits(),
            self.viewport.w.to_bits(),
            self.viewport.h.to_bits(),
            fonts_revision,
        );
        self.sync_selection_bindings();
        self.tree.run_observers();
        let content_changed = self.frame.cached_version != Some(version);
        let same_context = self.frame.cached_version.is_some_and(|previous| {
            (previous.1, previous.2, previous.3, previous.4)
                == (version.1, version.2, version.3, version.4)
        });
        let fill_patched = content_changed && same_context && self.patch_fill_changes();
        if fill_patched {
            self.frame.cached_version = Some(version);
        }
        let patched = fill_patched || (content_changed && self.patch_dirty_scene(version));
        if content_changed && !patched {
            self.sync_cached_fills();
        }
        if content_changed
            && !patched
            && (!self.text.nodes.is_empty()
                || self.frame.scene_structure != Some(self.tree.structure_epoch()))
        {
            let _span = probe::span(Phase::Text);
            self.sync_text_runs();
        }
        aqua_ui::layout::clear_measured_layouts();
        aqua_core::checkpoint::reach();
        let focused_scroll = |runtime: &Self| {
            runtime
                .tree
                .focused()
                .and_then(|node| runtime.text.entries.get(&node))
                .map(|entry| entry.scroll_x.to_bits())
        };
        let before_scroll = focused_scroll(self);
        self.update_text_scroll();
        let scroll_changed = before_scroll != focused_scroll(self);
        if scroll_changed
            && let Some(node) = self.tree.focused()
            && self.text.background_nodes.contains(&node)
        {
            self.mark_background_node_dirty(node);
        }
        let full_rebuild = content_changed && !patched;
        let rebuilt = full_rebuild || scroll_changed;
        if rebuilt {
            let _span = probe::span(Phase::Build);
            let emitted = self.emit_keyed();
            let same_topology = self.frame.scene_structure == Some(self.tree.structure_epoch())
                && emitted.len() == self.frame.cached_scene.len()
                && emitted.iter().zip(&self.frame.cached_scene).all(
                    |((key, item), (old, previous))| {
                        key == old
                            && std::mem::discriminant(item) == std::mem::discriminant(previous)
                    },
                );
            self.frame.cached_scene = emitted;
            self.fills.dirty = false;
            if !same_topology {
                self.index_fragments();
                self.text.nodes = self
                    .frame
                    .cached_scene
                    .iter()
                    .filter_map(|(key, item)| {
                        matches!(item, DisplayItem::Text { .. }).then_some(key.node())
                    })
                    .collect();
                self.rebuild_cached_background_nodes();
            }
            self.frame.scene_structure = Some(self.tree.structure_epoch());
            self.frame.scroll_revision = self.tree.scroll_revision();
            aqua_core::checkpoint::reach();
            self.text.native_paint_revisions = self
                .text
                .nodes
                .iter()
                .filter_map(|node| {
                    let record = self.tree.get(*node)?;
                    let NodeKind::Text(text) = &record.kind else {
                        return None;
                    };
                    let model = text.native_text_model.as_ref()?;
                    if !model.matches_text(text.text()) {
                        return None;
                    }
                    Some((*node, model.paint_revision()?))
                })
                .collect();
            self.work.frame.tree_scene_ops_emitted = self.frame.cached_scene.len();
            self.frame.cached_version = Some(version);
        } else {
            self.work.frame.tree_scene_reused = !patched;
            self.patch_scroll_offsets();
        }
        aqua_core::checkpoint::reach();
        let selection_items: Vec<_> = self
            .caret_selection_items()
            .into_iter()
            .filter(|(key, _)| {
                self.text.nodes.contains(&key.node())
                    && !matches!(
                        key,
                        SceneKey::CaretOpacityStart { .. } | SceneKey::CaretOpacityEnd { .. }
                    )
            })
            .collect();
        let (updated_bg_nodes, bg_keys_changed) =
            self.sync_text_backgrounds(full_rebuild, &selection_items)?;
        let selection_order: Vec<_> = selection_items.iter().map(|(key, _)| *key).collect();
        if !rebuilt
            && !self.frame.patched_topology
            && !bg_keys_changed
            && self.text.selection_order == selection_order
        {
            self.work.frame.scene_items_reconciled += selection_items.len();
            for (key, item) in selection_items {
                if let Some(id) = self.frame.scene_map.get(&key).copied() {
                    self.frame.scene.update(id, item);
                }
            }
            for node in updated_bg_nodes {
                if let Some(cached) = self.text.backgrounds.get(&node) {
                    self.work.frame.scene_items_reconciled += cached.items.len();
                    for (key, item) in &cached.items {
                        if let Some(id) = self.frame.scene_map.get(key).copied() {
                            self.frame.scene.update(id, item.clone());
                        }
                    }
                }
            }
        } else {
            self.sync_cached_fills();
            let mut dynamic = Vec::new();
            for node in &self.text.background_nodes {
                if let Some(cached) = self.text.backgrounds.get(node) {
                    dynamic.extend(cached.items.iter().cloned());
                }
            }
            dynamic.extend(selection_items);
            if dynamic.is_empty() && self.same_order(&self.frame.cached_scene) {
                for ((_, item), (_, id)) in
                    self.frame.cached_scene.iter().zip(&self.frame.scene_order)
                {
                    self.frame.scene.update(*id, item.clone());
                }
                self.work.frame.scene_items_reconciled = self.frame.cached_scene.len();
            } else {
                let items = self.interleave_dynamic(dynamic);
                self.work.frame.scene_items_reconciled = items.len();
                self.reconcile(items);
            }
            self.rebuild_fill_slots();
            self.tree.acknowledge_fills();
            self.text.selection_order = selection_order;
            self.text.background_keys_dirty = false;
        }
        aqua_core::checkpoint::reach();
        let now = self.clock;
        self.host.advance_motion(now);
        self.tree.finish_update_traces();
        self.tree.run_deferred_canvas_actions();
        Ok([
            self.host.motion_deadline(now),
            self.selection_deadline(),
            self.tree.scroll_lift_deadline(),
            self.tooltip_deadline(),
            timelines.then_some(now),
        ]
        .into_iter()
        .flatten()
        .min_by(f64::total_cmp))
    }

    #[must_use]
    pub fn build_error(&self) -> Option<&str> {
        self.frame.last_build_error.as_deref()
    }

    fn patch_scroll_offsets(&mut self) {
        if self.frame.scroll_revision == self.tree.scroll_revision() {
            return;
        }
        self.frame.scroll_revision = self.tree.scroll_revision();
        for (node, item) in self.tree.scroll_translations() {
            let key = SceneKey::ScrollOffset { node };
            let Some(slot) = self.frame.cached_scene.iter_mut().find(|(k, _)| *k == key) else {
                continue;
            };
            slot.1 = item.clone();
            if let Some(id) = self.frame.scene_map.get(&key).copied() {
                self.frame.scene.update(id, item);
            }
            self.work.frame.scene_items_reconciled += 1;
        }
    }

    fn emit_keyed(&mut self) -> Vec<(SceneKey, DisplayItem)> {
        let items = self.emit_tree_keyed();
        self.wrap_motion_groups(items)
    }

    fn emit_tree_keyed(&mut self) -> Vec<(SceneKey, DisplayItem)> {
        let items = self.tree.emit_scene();
        for (node, _) in &items {
            self.tree
                .trace_work(*node, aqua_ui::program::WorkStage::SceneRebuilt);
        }
        self.key_tree_items(items)
    }

    fn clips_text(&self, node: NodeId, item: &DisplayItem) -> bool {
        matches!(item, DisplayItem::Text { .. })
            && self.tree.get(node).is_some_and(|record| {
                matches!(&record.kind, NodeKind::Text(text) if text.is_editable() || text.overflow.is_some())
            })
    }

    pub(super) fn key_tree_items(
        &mut self,
        items: Vec<(NodeId, DisplayItem)>,
    ) -> Vec<(SceneKey, DisplayItem)> {
        let text_clips = items
            .iter()
            .filter(|(node, item)| self.clips_text(*node, item))
            .count();
        let mut out = Vec::with_capacity(items.len() + 2 * text_clips);
        let mut counts = vec![0u32; items.len()];
        let mut overflow = HashMap::<NodeId, u32>::new();
        for (node, item) in items {
            let op = counts
                .get_mut(node.raw().index as usize)
                .unwrap_or_else(|| overflow.entry(node).or_default());
            let offset_slot = matches!(item, DisplayItem::PushTransform(_))
                && self.tree.scroll_translate_op(node) == Some(*op);
            let key = match offset_slot {
                true => SceneKey::ScrollOffset { node },
                false => {
                    let key = SceneKey::Tree { node, op: *op };
                    *op += 1;
                    key
                }
            };
            let item = match item {
                DisplayItem::Text {
                    gradient,
                    mut at,
                    run,
                    color,
                    opacity,
                } => {
                    let (run_id, rev) = self.ensure_run_for(node);
                    let _ = run;
                    let color = self
                        .tree
                        .get(node)
                        .and_then(|record| match &record.kind {
                            NodeKind::Text(text) if text.is_placeholder() => {
                                Some(text.placeholder_color.unwrap_or(Oklch {
                                    alpha: color.alpha * 0.45,
                                    ..color
                                }))
                            }
                            _ => None,
                        })
                        .unwrap_or(color);
                    if let Some(entry) = self.text.entries.get(&node) {
                        at[0] -= entry.scroll_x;
                    }
                    DisplayItem::Text {
                        gradient,
                        at,
                        run: TextRun {
                            id: run_id.0,
                            revision: rev,
                        },
                        color,
                        opacity,
                    }
                }
                other => other,
            };
            let clip = if self.clips_text(node, &item) {
                self.text_rect(node)
            } else {
                None
            };
            if let Some(bounds) = clip {
                out.push((
                    SceneKey::TextClipStart { node },
                    if self.color_profile == aqua_core::ColorProfile::EncodedSrgb {
                        DisplayItem::PushContentMask { bounds }
                    } else {
                        DisplayItem::PushClip {
                            bounds,
                            radius: 0.0,
                        }
                    },
                ));
            }
            let decorations = match &item {
                DisplayItem::Text {
                    at, color, opacity, ..
                } => self.text.entries.get(&node).and_then(|entry| {
                    let guard = self.runs.lock();
                    let layout = guard.resolve(entry.run)?.layout;
                    Some(
                        layout
                            .decorations()
                            .into_iter()
                            .enumerate()
                            .map(|(index, decoration)| {
                                let bounds = decoration.bounds;
                                let mut fill =
                                    decoration.color_srgb.map_or(*color, |[r, g, b, a]| {
                                        Oklch::from_srgb8(r, g, b, a as f32 / 255.0)
                                    });
                                fill.alpha *= opacity;
                                (
                                    SceneKey::TextDecoration {
                                        node,
                                        index: index as u32,
                                    },
                                    DisplayItem::Rect {
                                        bounds: Rect::from_edges(
                                            at[0] + bounds.x / self.scale,
                                            at[1] + bounds.y / self.scale,
                                            at[0] + (bounds.x + bounds.w) / self.scale,
                                            at[1] + (bounds.y + bounds.h) / self.scale,
                                        ),
                                        radius: 0.0,
                                        fill,
                                        border_width: 0.0,
                                        border_color: Oklch::TRANSPARENT,
                                        shadow: None,
                                    },
                                )
                            })
                            .collect::<Vec<_>>(),
                    )
                }),
                _ => None,
            };
            let glyphs = match &item {
                DisplayItem::Text { at, opacity, .. } => self.tree.get(node).and_then(|record| {
                    let NodeKind::Text(text) = &record.kind else {
                        return None;
                    };
                    if text.is_placeholder() || text.password || text.shaping_spans().is_empty() {
                        return None;
                    }
                    let entry = self.text.entries.get(&node)?;
                    let guard = self.runs.lock();
                    let layout = guard.resolve(entry.run)?.layout;
                    Some(
                        text.inline_glyphs
                            .iter()
                            .enumerate()
                            .filter_map(|(index, glyph)| {
                                let caret = layout.caret_position(CaretPosition {
                                    byte: glyph.byte,
                                    affinity: CaretAffinity::Downstream,
                                })?;
                                let left = at[0] + caret.x / self.scale;
                                let top = at[1]
                                    + caret.y_top / self.scale
                                    + (caret.height / self.scale - glyph.size) / 2.0;
                                let (width, height) = match glyph.intrinsic {
                                    Some((width, height))
                                        if width > 0.0 && height > 0.0 && width > height =>
                                    {
                                        (glyph.size, glyph.size * height / width)
                                    }
                                    Some((width, height)) if width > 0.0 && height > 0.0 => {
                                        (glyph.size * width / height, glyph.size)
                                    }
                                    _ => (glyph.size, glyph.size),
                                };
                                let bounds = Rect::from_edges(
                                    left + (glyph.size - width) / 2.0,
                                    top + (glyph.size - height) / 2.0,
                                    left + (glyph.size + width) / 2.0,
                                    top + (glyph.size + height) / 2.0,
                                );
                                Some((
                                    SceneKey::TextInlineGlyph {
                                        node,
                                        index: index as u32,
                                    },
                                    DisplayItem::Vector {
                                        bounds,
                                        source: glyph.source.clone(),
                                        opacity: *opacity,
                                    },
                                ))
                            })
                            .collect::<Vec<_>>(),
                    )
                }),
                _ => None,
            };
            let inline_paints = match &item {
                DisplayItem::Text { at, opacity, .. } => self.tree.get(node).and_then(|record| {
                    let NodeKind::Text(text) = &record.kind else {
                        return None;
                    };
                    if text.is_placeholder() || text.password || text.inline_paints.is_empty() {
                        return None;
                    }
                    let entry = self.text.entries.get(&node)?;
                    let guard = self.runs.lock();
                    let layout = guard.resolve(entry.run)?.layout;
                    let mut items = Vec::new();
                    for (index, paint) in text.inline_paints.iter().enumerate() {
                        let Some(start) = layout.caret_position(CaretPosition {
                            byte: paint.bytes.start,
                            affinity: CaretAffinity::Downstream,
                        }) else {
                            continue;
                        };
                        let Some(end) = layout.caret_position(CaretPosition {
                            byte: paint.bytes.end,
                            affinity: CaretAffinity::Upstream,
                        }) else {
                            continue;
                        };
                        let side = (end.x - start.x) / self.scale;
                        if side <= 0.0 {
                            continue;
                        }
                        let line_height = start.height / self.scale;
                        let left = at[0] + start.x / self.scale;
                        let line_top = at[1] + start.y_top / self.scale;
                        let key = |part| SceneKey::TextInlinePaint {
                            node,
                            index: index as u32,
                            part,
                        };
                        match &paint.content {
                            aqua_ui::tree::TextInlinePaintContent::Svg { source, tint } => {
                                let y = line_top + (line_height - side) / 2.0;
                                items.push((
                                    key(0),
                                    DisplayItem::SvgMask {
                                        bounds: Rect::from_edges(left, y, left + side, y + side),
                                        source: source.clone(),
                                        tint: *tint,
                                        opacity: *opacity,
                                    },
                                ));
                            }
                            aqua_ui::tree::TextInlinePaintContent::FixedSvg {
                                source,
                                tint,
                                size,
                                intrinsic,
                            } => {
                                let (width, height) = match intrinsic {
                                    Some((width, height))
                                        if *width > 0.0 && *height > 0.0 && width > height =>
                                    {
                                        (*size, *size * height / width)
                                    }
                                    Some((width, height)) if *width > 0.0 && *height > 0.0 => {
                                        (*size * width / height, *size)
                                    }
                                    _ => (*size, *size),
                                };
                                let x = left + (*size - width) / 2.0;
                                let y =
                                    line_top + (line_height - *size) / 2.0 + (*size - height) / 2.0;
                                items.push((
                                    key(0),
                                    DisplayItem::SvgMask {
                                        bounds: Rect::from_edges(x, y, x + width, y + height),
                                        source: source.clone(),
                                        tint: *tint,
                                        opacity: *opacity,
                                    },
                                ));
                            }
                            aqua_ui::tree::TextInlinePaintContent::Image {
                                image,
                                roundness,
                                rings,
                            } => {
                                let Some(line) = layout.caret_line(CaretPosition {
                                    byte: paint.bytes.start,
                                    affinity: CaretAffinity::Downstream,
                                }) else {
                                    continue;
                                };
                                let snapped = |at: f32| (at * self.scale).round() / self.scale;
                                let baseline = snapped(at[1] + line.baseline_y / self.scale);
                                let size =
                                    baseline - snapped(baseline - line.cap_height / self.scale);
                                if size <= 0.0 {
                                    continue;
                                }
                                let x = snapped(left + (side - size) / 2.0);
                                let bounds =
                                    Rect::from_edges(x, baseline - size, x + size, baseline);
                                let radius = size * roundness.clamp(0.0, 0.5);
                                items.push((
                                    key(0),
                                    DisplayItem::PushRoundedClip {
                                        bounds,
                                        corners: aqua_core::CornerRadii::uniform(radius),
                                    },
                                ));
                                items.push((
                                    key(1),
                                    DisplayItem::Image {
                                        bounds,
                                        layer: aqua_core::scene::media_layer(image.id()),
                                        fit: aqua_core::image::ImageFit::Cover,
                                        position: Point::new(0.5, 0.5),
                                        source: Rect::from_edges(0.0, 0.0, 1.0, 1.0),
                                        opacity: *opacity,
                                        rounded_clip: 0.0,
                                    },
                                ));
                                items.push((key(2), DisplayItem::PopClip));
                                for (part, ring) in (3..).zip(rings.iter()) {
                                    if let Some(path) = inline_ring(bounds, radius, ring, *opacity)
                                    {
                                        items.push((
                                            key(part),
                                            DisplayItem::VectorPath {
                                                transformed_window_logical_bounds: bounds,
                                                path,
                                            },
                                        ));
                                    }
                                }
                            }
                            aqua_ui::tree::TextInlinePaintContent::Swatch {
                                fill,
                                edge,
                                centered,
                            } => {
                                let size = (side * 0.78).min(line_height * 0.62);
                                let x = left + if *centered { (side - size) / 2.0 } else { 0.0 };
                                let y = line_top + (line_height - size) / 2.0;
                                let bounds = Rect::from_edges(x, y, x + size, y + size);
                                let corners = aqua_core::CornerRadii::uniform(size * 0.22);
                                let mut fill = *fill;
                                let mut edge = *edge;
                                fill.a *= *opacity;
                                edge.a *= *opacity;
                                items.push((
                                    key(0),
                                    DisplayItem::BackgroundPaint {
                                        bounds,
                                        corners,
                                        background: aqua_core::BackgroundPaint::Solid(fill),
                                    },
                                ));
                                items.push((
                                    key(1),
                                    DisplayItem::HslaBorder {
                                        bounds,
                                        corners,
                                        widths: aqua_core::Insets::uniform(1.0),
                                        color: edge,
                                        dashed: false,
                                    },
                                ));
                            }
                        }
                    }
                    Some(items)
                }),
                _ => None,
            };
            out.push((key, item));
            if let Some(decorations) = decorations {
                out.extend(decorations);
            }
            if let Some(glyphs) = glyphs {
                out.extend(glyphs);
            }
            if let Some(paints) = inline_paints {
                out.extend(paints);
            }
            if clip.is_some() {
                out.push((SceneKey::TextClipEnd { node }, DisplayItem::PopClip));
            }
        }
        out
    }

    fn interleave_dynamic(
        &self,
        dynamic: Vec<(SceneKey, DisplayItem)>,
    ) -> Vec<(SceneKey, DisplayItem)> {
        if dynamic.is_empty() {
            return self.frame.cached_scene.clone();
        }
        let count = dynamic.len();
        let mut grouped: HashMap<NodeId, Vec<(SceneKey, DisplayItem)>> = HashMap::new();
        for (key, item) in dynamic {
            grouped.entry(key.node()).or_default().push((key, item));
        }
        let mut keyed = Vec::with_capacity(self.frame.cached_scene.len() + count);
        for (key, item) in self.frame.cached_scene.iter().cloned() {
            let after = match matches!(item, DisplayItem::Text { .. }) {
                true => grouped
                    .remove(&key.node())
                    .map(|items| {
                        let (after, before): (Vec<_>, Vec<_>) = items
                            .into_iter()
                            .partition(|(key, _)| matches!(key, SceneKey::SelectionInkEnd { .. }));
                        keyed.extend(before);
                        after
                    })
                    .unwrap_or_default(),
                false => Vec::new(),
            };
            keyed.push((key, item));
            keyed.extend(after);
        }
        keyed
    }

    fn same_order(&self, items: &[(SceneKey, DisplayItem)]) -> bool {
        self.frame.scene_order.len() == items.len()
            && self
                .frame
                .scene_order
                .iter()
                .zip(items)
                .all(|((before, _), (after, _))| before == after)
    }

    fn reconcile(&mut self, items: Vec<(SceneKey, DisplayItem)>) {
        if self.same_order(&items) {
            for ((_, item), (_, id)) in items.into_iter().zip(&self.frame.scene_order) {
                self.frame.scene.update(*id, item);
            }
            return;
        }
        let live: HashSet<_> = items.iter().map(|(key, _)| *key).collect();
        self.frame
            .scene
            .remove_batch(self.frame.scene_order.drain(..).filter_map(|(key, id)| {
                if live.contains(&key) {
                    return None;
                }
                self.frame.scene_map.remove(&key);
                Some(id)
            }));
        let mut ids = Vec::with_capacity(items.len());
        self.frame.scene_order.reserve(items.len());
        for (key, item) in items {
            let id = match self.frame.scene_map.get(&key).copied() {
                Some(id) => {
                    self.frame.scene.update(id, item);
                    id
                }
                None => {
                    let id = self.frame.scene.insert(item);
                    self.frame.scene_map.insert(key, id);
                    id
                }
            };
            self.frame.scene_order.push((key, id));
            ids.push(id);
        }
        assert!(self.frame.scene.set_order(&ids));
    }

    #[must_use]
    pub fn scene(&self) -> &Scene {
        &self.frame.scene
    }

    pub fn scene_mut(&mut self) -> &mut Scene {
        &mut self.frame.scene
    }
}
