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

mod canvas;
mod commands;
mod content;
mod dirty;
pub mod interaction;
mod layout;
mod observe;
mod scene;
mod semantics;
mod text;
mod timeline;
mod topology;
mod update;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;

use aqua_core::{Arena, NodeId, Oklch, Point, RawId, Rect, Size};
use taffy::TaffyTree;

use crate::style::{LayoutStyle, Paint};
use canvas::{DeferredCanvasAction, RegisteredCanvasPainter};
use content::set_fill_slot;
use scene::{PointerHit, ScrollSlot};
use semantics::ModalScope;
use timeline::TimelineRun;
use topology::KeySlot;

pub use canvas::{CanvasPaintCallback, CanvasPaintContext, ContextCanvasPaintCallback};
pub use commands::{
    AccessibilityRequest, ActionCallback, ActionEvent, ActionKind, ActivationSource, CommandSink,
    UiCommand,
};
pub(crate) use content::valid_text_opacity;
pub use content::{
    BoxContent, CanvasContent, HslTextAppearance, MediaContent, NativeTextModel, NodeKind,
    NodeSpec, ScrollContent, TextAppearance, TextBacking, TextContent, TextInlineGlyph,
    TextInlinePaint, TextInlinePaintContent, TextInlineRing, ViewportContent,
};
pub use layout::FrameStats;
pub(crate) use layout::{BodyFrame, RowStand};
pub use observe::{ObserveCallback, PrepaintCallback};
pub(crate) use scene::VisualSpace;
pub use semantics::NodeSemantics;
pub use text::{LeafCtx, LeafText, MeasureMemo};
pub use timeline::{MotionGroups, MotionPresentation};
pub use topology::{hash_key, KeyHash};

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

    pub fn take_visited(&self) -> usize {
        self.visited.replace(0)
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

    #[must_use]
    pub fn rect(&self, id: NodeId) -> Option<Rect> {
        self.get(id)?.bounds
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
