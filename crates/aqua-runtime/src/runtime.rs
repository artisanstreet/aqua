use aqua_core::{Rect, Size};
use aqua_reactive::{Runtime as ReactiveRuntime, Scope};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::{
    binding::MountError,
    motion::Seconds,
    overlay_host::OverlayHost,
    tree::{NodeKind, UiTree},
};

mod access;
mod content;
mod detached;
mod diagnostic;
mod frame;
mod incremental;
mod interaction;
mod keyed_focus;
mod machine;
mod overlays;
mod paint;
mod render_motion;
mod settle;
mod text;
mod wheel;
mod work;

pub use detached::DetachedPopup;
pub use diagnostic::{Diagnostic, LocatedRender};
pub use interaction::InputDispatchOutcome;
pub use machine::{GpuState, ImeRequestError};
pub use overlays::{PopupError, PopupFocus, PopupOptions};
pub use text::{NativeTextService, TextFrontier};
pub use work::{FrameWork, Work};

use content::ContentState;
use diagnostic::Diagnostics;
use frame::FrameState;
use incremental::FragmentState;
use interaction::TextInteraction;
use machine::Bridge;
use overlays::OverlayState;
use paint::FillState;
use render_motion::MotionState;
use text::TextState;
use work::WorkState;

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
    tree: UiTree,
    runtime: ReactiveRuntime,
    scope: Scope,
    host: OverlayHost,
    fonts: SharedFonts,
    runs: SharedRuns,
    color_profile: aqua_core::ColorProfile,
    viewport: Rect,
    scale: f32,
    clock: Seconds,
    disposed: bool,
    content: ContentState,
    frame: FrameState,
    fragments: FragmentState,
    fills: FillState,
    text: TextState,
    motion: MotionState,
    interaction: TextInteraction,
    overlays: OverlayState,
    work: WorkState,
    diagnostics: Diagnostics,
    bridge: Bridge,
}

impl Runtime {
    #[must_use]
    pub fn new(fonts: SharedFonts, runs: SharedRuns) -> Self {
        let runtime = ReactiveRuntime::new();
        let scope = runtime.create_scope();
        Self {
            tree: UiTree::new(),
            runtime,
            scope,
            host: OverlayHost::new(Rect::ZERO),
            fonts,
            runs,
            color_profile: aqua_core::ColorProfile::AquaLinear,
            viewport: Rect::ZERO,
            scale: 1.0,
            clock: 0.0,
            disposed: false,
            content: ContentState::default(),
            frame: FrameState::default(),
            fragments: FragmentState::default(),
            fills: FillState::default(),
            text: TextState::default(),
            motion: MotionState::default(),
            interaction: TextInteraction::default(),
            overlays: OverlayState::default(),
            work: WorkState::new(),
            diagnostics: Diagnostics::default(),
            bridge: Bridge::new(),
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
            for (&node, cached) in &mut self.text.backgrounds {
                cached.layout_dirty = true;
                cached.items_dirty = true;
                self.text.dirty_background_nodes.insert(node);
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
        for (_, popup) in self.overlays.bound_popups.drain() {
            popup.view.dispose();
        }
        self.overlays.select_popups.clear();
        self.overlays.tooltip = overlays::TooltipState::Idle;
        if let Some(view) = self.content.view.take() {
            view.dispose();
        }
        self.scope.clone().dispose();
        let runs: Vec<aqua_text::RunId> = self.text.entries.drain().map(|(_, e)| e.run).collect();
        self.text.background_nodes.clear();
        self.text.backgrounds.clear();
        self.text.dirty_background_nodes.clear();
        self.text.selected_background_nodes.clear();
        self.text.selection_order.clear();
        self.text.background_keys_dirty = false;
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
