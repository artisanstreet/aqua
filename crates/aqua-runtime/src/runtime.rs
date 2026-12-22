use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use aqua_core::{DisplayItem, Insets, NodeId, Rect, Size};
use aqua_protocol::DragRegions;
use aqua_reactive::{Runtime as ReactiveRuntime, Scope};
use aqua_scene::Scene;
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::{
    binding::{MountError, View},
    element::Element,
    motion::Seconds,
    overlay_host::OverlayHost,
    tree::{NodeKind, UiTree},
};

mod access;
mod content;
mod detached;
mod frame;
mod incremental;
mod interaction;
mod keyed_focus;
mod machine;
mod overlays;
mod paint;
mod render_motion;
mod text;
mod wheel;
mod work;

pub use detached::DetachedPopup;
pub use interaction::InputDispatchOutcome;
pub use machine::{GpuState, ImeRequestError};
pub use overlays::{PopupError, PopupFocus, PopupOptions};
pub use text::{NativeTextService, TextFrontier};
pub use work::FrameWork;

use frame::{SceneKey, ViewportCap};
use interaction::TextInteraction;
use text::{CachedTextBackground, TextEntry};
use work::{FrameWorkWindow, PaintRebuilds};

#[derive(Debug)]
pub enum RuntimeError {
    NoViewMounted,
    Disposed,
    AlreadyMounted,
    Build(String),
    Mount(MountError),
}

impl std::fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RuntimeError::Disposed => write!(f, "runtime is disposed"),
            RuntimeError::NoViewMounted => write!(f, "no view mounted: call mount() first"),
            RuntimeError::AlreadyMounted => {
                write!(f, "view already mounted: call refresh() or dispose() first")
            }
            RuntimeError::Build(e) => write!(f, "ui build failed: {e}"),
            RuntimeError::Mount(e) => write!(f, "ui mount failed: {e}"),
        }
    }
}

impl std::error::Error for RuntimeError {}

pub struct Runtime {
    fill_slots: Vec<Option<paint::FillSlot>>,
    cached_fills_dirty: bool,
    color_profile: aqua_core::ColorProfile,
    interaction: TextInteraction,
    glides: crate::render::scroll::ScrollGlides,
    presented_tracks: aqua_motion::TrackSet,
    motion_rt: aqua_ui::motion::runtime::MotionRuntime,
    selection_background: Option<aqua_core::BackgroundPaint>,
    selection_ink: Option<aqua_core::Hsla>,
    motion_seen: Option<(u64, u64, u32, u32)>,
    motion_sent: HashMap<aqua_motion::TrackId, Vec<(NodeId, f32)>>,
    tooltip_state: overlays::TooltipState,
    bound_popups: HashMap<aqua_ui::overlay::OverlayId, overlays::BoundPopup>,
    select_popups: HashMap<NodeId, aqua_ui::overlay::OverlayId>,
    tree: UiTree,
    runtime: ReactiveRuntime,
    scope: Scope,
    view: Option<View>,
    host: OverlayHost,
    fonts: SharedFonts,
    runs: SharedRuns,
    viewport: Rect,
    overlay_insets: Insets,
    overlay_beside: Option<Insets>,
    scale: f32,
    scene_map: HashMap<SceneKey, NodeId>,
    scene_order: Vec<(SceneKey, NodeId)>,
    text_runs: HashMap<NodeId, TextEntry>,
    scene: Scene,
    chrome_regions: Option<DragRegions>,
    last_build_error: Option<String>,
    footprint_report: Option<Seconds>,
    structural: Rc<RefCell<Option<Element>>>,
    disposed: bool,
    clock: Seconds,
    cached_scene: Vec<(SceneKey, DisplayItem)>,
    fragment_slots: HashMap<NodeId, Vec<usize>>,
    scene_structure: Option<u64>,
    fragment_spans: HashMap<NodeId, std::ops::Range<usize>>,
    patched_topology: bool,
    cached_text_nodes: HashSet<NodeId>,
    cached_background_nodes: HashSet<NodeId>,
    text_background_cache: HashMap<NodeId, CachedTextBackground>,
    dirty_background_nodes: HashSet<NodeId>,
    selected_background_nodes: HashSet<NodeId>,
    background_keys_dirty: bool,
    viewport_caps: Option<(u64, Vec<ViewportCap>)>,
    native_paint_revisions: HashMap<NodeId, u64>,
    selection_order: Vec<SceneKey>,
    cached_version: Option<(u64, u32, u32, u32, u64)>,
    scroll_revision: u64,
    frame_work: FrameWork,
    frame_work_window: Option<FrameWorkWindow>,
    diagnostics: Vec<String>,
    paint_rebuilds: PaintRebuilds,
    bridge: machine::Bridge,
}

impl Runtime {
    #[must_use]
    pub fn new(fonts: SharedFonts, runs: SharedRuns) -> Self {
        let runtime = ReactiveRuntime::new();
        let scope = runtime.create_scope();
        Self {
            color_profile: aqua_core::ColorProfile::AquaLinear,
            interaction: TextInteraction::default(),
            glides: crate::render::scroll::ScrollGlides::default(),
            presented_tracks: aqua_motion::TrackSet::default(),
            motion_rt: aqua_ui::motion::runtime::MotionRuntime::default(),
            selection_background: None,
            selection_ink: None,
            motion_seen: None,
            motion_sent: HashMap::new(),
            tooltip_state: overlays::TooltipState::Idle,
            bound_popups: HashMap::new(),
            select_popups: HashMap::new(),
            tree: UiTree::new(),
            runtime,
            scope,
            view: None,
            host: OverlayHost::new(Rect::ZERO),
            fonts,
            runs,
            viewport: Rect::ZERO,
            overlay_insets: Insets::default(),
            overlay_beside: None,
            scale: 1.0,
            fill_slots: Vec::new(),
            cached_fills_dirty: false,
            scene_map: HashMap::new(),
            scene_order: Vec::new(),
            text_runs: HashMap::new(),
            scene: Scene::new(),
            chrome_regions: None,
            structural: Rc::new(RefCell::new(None)),
            last_build_error: None,
            footprint_report: std::env::var_os("AQUA_MEMORY_REPORT")
                .is_some_and(|value| value == "1")
                .then_some(0.0),
            disposed: false,
            clock: 0.0,
            cached_scene: Vec::new(),
            fragment_slots: HashMap::new(),
            scene_structure: None,
            fragment_spans: HashMap::new(),
            patched_topology: false,
            cached_text_nodes: HashSet::new(),
            cached_background_nodes: HashSet::new(),
            text_background_cache: HashMap::new(),
            dirty_background_nodes: HashSet::new(),
            selected_background_nodes: HashSet::new(),
            background_keys_dirty: false,
            viewport_caps: None,
            native_paint_revisions: HashMap::new(),
            selection_order: Vec::new(),
            cached_version: None,
            scroll_revision: 0,
            frame_work: FrameWork::default(),
            frame_work_window: None,
            diagnostics: Vec::new(),
            paint_rebuilds: PaintRebuilds::default(),
            bridge: machine::Bridge::new(),
        }
    }

    #[must_use]
    pub fn with_color_profile(mut self, profile: aqua_core::ColorProfile) -> Self {
        if self.color_profile != profile {
            self.color_profile = profile;
            self.tree
                .set_encoded_paint(profile == aqua_core::ColorProfile::EncodedSrgb);
            let text_nodes: Vec<_> = self
                .tree
                .traverse()
                .into_iter()
                .filter(|node| {
                    self.tree
                        .get(*node)
                        .is_some_and(|record| matches!(record.kind, NodeKind::Text(_)))
                })
                .collect();
            for node in text_nodes {
                self.tree.mark_layout_dirty(node);
            }
            for (&node, cached) in &mut self.text_background_cache {
                cached.layout_dirty = true;
                cached.items_dirty = true;
                self.dirty_background_nodes.insert(node);
            }
        }
        self
    }

    #[must_use]
    pub fn color_profile(&self) -> aqua_core::ColorProfile {
        self.color_profile
    }

    pub fn dispose(&mut self) {
        if self.disposed {
            return;
        }
        self.disposed = true;
        self.tree.dispose_regions();
        self.interaction = TextInteraction::default();
        for (_, popup) in self.bound_popups.drain() {
            popup.view.dispose();
        }
        self.select_popups.clear();
        self.tooltip_state = overlays::TooltipState::Idle;
        if let Some(view) = self.view.take() {
            view.dispose();
        }
        self.scope.clone().dispose();
        let runs: Vec<aqua_text::RunId> = self.text_runs.drain().map(|(_, e)| e.run).collect();
        self.cached_background_nodes.clear();
        self.text_background_cache.clear();
        self.dirty_background_nodes.clear();
        self.selected_background_nodes.clear();
        self.selection_order.clear();
        self.background_keys_dirty = false;
        if !runs.is_empty() {
            let mut registry = self.runs.lock();
            for run in runs {
                registry.remove(run);
            }
        }
    }

    #[must_use]
    pub fn now_secs(&self) -> Seconds {
        self.clock
    }

    pub fn advance_clock(&mut self, now: Seconds) {
        if now.is_finite() && now > self.clock {
            self.clock = now;
            self.tree.advance_control_clock(now);
        }
    }

    #[must_use]
    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    #[must_use]
    pub fn runtime(&self) -> &ReactiveRuntime {
        &self.runtime
    }

    #[must_use]
    pub fn tree(&self) -> &UiTree {
        &self.tree
    }

    pub fn tree_mut(&mut self) -> &mut UiTree {
        &mut self.tree
    }

    #[must_use]
    pub fn host(&self) -> &OverlayHost {
        &self.host
    }

    pub fn host_mut(&mut self) -> &mut OverlayHost {
        &mut self.host
    }

    #[must_use]
    pub fn text_scale(&self) -> f32 {
        self.tree.text_scale()
    }

    pub fn set_text_scale(&mut self, scale: f32) -> bool {
        self.tree.set_text_scale(scale)
    }

    #[must_use]
    pub fn viewport(&self) -> Size {
        Size::new(self.viewport.w, self.viewport.h)
    }

    #[must_use]
    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn set_viewport(&mut self, width: f32, height: f32, scale: f32) {
        let rect = Rect::from_edges(0.0, 0.0, width.max(0.0), height.max(0.0));
        if rect != self.viewport {
            self.viewport = rect;
            self.host.set_viewport(&mut self.tree, rect);
            self.place_overlay_areas();
        }
        self.scale = scale.max(0.125);
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.dispose();
    }
}
