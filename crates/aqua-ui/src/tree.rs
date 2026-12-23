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
mod work;

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use aqua_core::{Arena, NodeId, Oklch, Point, Rect};

use crate::style::{LayoutStyle, Paint};
use canvas::CanvasState;
use commands::CommandState;
use content::set_fill_slot;
use dirty::DirtyState;
use layout::LayoutState;
use observe::ObserveState;
use scene::SceneState;
use semantics::SemanticsState;
use text::TextState;
use timeline::TimelineState;
use topology::TopologyState;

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
pub use work::TreeWork;

/// One retained node.
#[repr(C)]
pub struct NodeRecord {
    pub(crate) origin: aqua_reactive::Origin,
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
    nodes: Arena<NodeRecord>,
    root: Option<NodeId>,
    work: Cell<TreeWork>,
    diagnostics: Vec<crate::UiDiagnostic>,
    canvas: CanvasState,
    pub(crate) commands: CommandState,
    pub(crate) dirty: DirtyState,
    layout: LayoutState,
    observe: ObserveState,
    scene: SceneState,
    pub(crate) semantics: SemanticsState,
    pub(crate) text: TextState,
    timeline: TimelineState,
    topology: TopologyState,
    interaction: interaction::InteractionStore,
    pub(crate) control_theme: crate::theme::ControlTheme,
    pub(crate) control_skins: HashMap<NodeId, crate::theme::Skin>,
    pub(crate) control_router: crate::controls::ControlRouter,
    pub(crate) type_ahead: crate::navigation::TypeAhead,
    pub(crate) roving: HashMap<NodeId, NodeId>,
    pub(crate) scroll_gesture: crate::scroll_gesture::ScrollGesture,
    pub(crate) scroll_physics: crate::scroll_gesture::ScrollPhysics,
    pub(crate) overscroll: Vec<(NodeId, Point)>,
    pub(crate) input: crate::input::InputRouter,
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
            nodes: Arena::new(),
            root: None,
            work: Cell::new(TreeWork::default()),
            diagnostics: Vec::new(),
            canvas: CanvasState::default(),
            commands: CommandState::default(),
            dirty: DirtyState::default(),
            layout: LayoutState::default(),
            observe: ObserveState::default(),
            scene: SceneState::default(),
            semantics: SemanticsState::default(),
            text: TextState::default(),
            timeline: TimelineState::default(),
            topology: TopologyState::default(),
            interaction: interaction::InteractionStore::default(),
            control_theme: crate::theme::ControlTheme::default(),
            control_skins: HashMap::default(),
            control_router: crate::controls::ControlRouter::default(),
            type_ahead: crate::navigation::TypeAhead::Idle,
            roving: HashMap::default(),
            scroll_gesture: crate::scroll_gesture::ScrollGesture::Idle,
            scroll_physics: crate::scroll_gesture::ScrollPhysics::default(),
            overscroll: Vec::new(),
            input: crate::input::InputRouter::default(),
        }
    }

    pub fn take_visited(&self) -> usize {
        self.topology.visited.replace(0)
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

    #[must_use]
    pub fn origin(&self, id: NodeId) -> Option<&'static std::panic::Location<'static>> {
        self.get(id)?.origin.at()
    }

    pub fn report(&mut self, diagnostic: crate::UiDiagnostic) {
        self.diagnostics.push(diagnostic);
    }

    pub fn take_diagnostics(&mut self) -> Vec<crate::UiDiagnostic> {
        std::mem::take(&mut self.diagnostics)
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
        self.text.index.candidates.insert(id);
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
            taffy_nodes: self.layout.taffy.total_node_count(),
            layout_slots: self.layout.tmap.capacity() + self.layout.content.capacity(),
            interaction_entries: self.interaction.entry_capacity(),
            canvas_painters: self.canvas.painters.len(),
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
        self.topology
            .visited
            .set(self.topology.visited.get() + out.len());
        out
    }
}
