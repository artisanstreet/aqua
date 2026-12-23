use aqua_protocol::probe::{self, Metric};
use aqua_ui::motion::Seconds;

use super::Runtime;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameWork {
    pub text_nodes_checked: usize,
    pub text_source_bytes: usize,
    pub text_runs_shaped: usize,
    pub tree_scene_ops_emitted: usize,
    pub scene_items_reconciled: usize,
    pub tree_scene_reused: bool,
    pub tree_nodes_visited: usize,
    pub layouts: usize,
    pub region_layouts: usize,
    pub layout_nodes_measured: usize,
    pub layout_nodes_committed: usize,
    pub layout_nodes_visited: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct FrameWorkWindow {
    started: Seconds,
    builds: usize,
    total: FrameWork,
    reused: usize,
    max_visited: usize,
}

impl FrameWorkWindow {
    pub(super) fn record(&mut self, now: Seconds, work: FrameWork) -> Option<String> {
        if self.builds == 0 {
            self.started = now;
        }
        self.builds += 1;
        self.reused += usize::from(work.tree_scene_reused);
        self.max_visited = self.max_visited.max(work.tree_nodes_visited);
        let total = &mut self.total;
        total.text_nodes_checked += work.text_nodes_checked;
        total.text_source_bytes += work.text_source_bytes;
        total.text_runs_shaped += work.text_runs_shaped;
        total.tree_scene_ops_emitted += work.tree_scene_ops_emitted;
        total.scene_items_reconciled += work.scene_items_reconciled;
        total.tree_nodes_visited += work.tree_nodes_visited;
        total.layouts += work.layouts;
        total.region_layouts += work.region_layouts;
        total.layout_nodes_measured += work.layout_nodes_measured;
        total.layout_nodes_committed += work.layout_nodes_committed;
        total.layout_nodes_visited += work.layout_nodes_visited;
        let total = *total;
        (now - self.started >= 1.0).then(|| {
            let line = format!(
                "aqua-work: builds={} scene_reused={} nodes_visited={} max_visited={} layouts={} measured={} committed={} layout_visited={} text_checked={} shaped={} src_bytes={} ops_emitted={} reconciled={}",
                self.builds,
                self.reused,
                total.tree_nodes_visited,
                self.max_visited,
                total.layouts,
                total.layout_nodes_measured,
                total.layout_nodes_committed,
                total.layout_nodes_visited,
                total.text_nodes_checked,
                total.text_runs_shaped,
                total.text_source_bytes,
                total.tree_scene_ops_emitted,
                total.scene_items_reconciled,
            );
            *self = Self::default();
            line
        })
    }
}

const PAINT_REBUILD_STREAK: u32 = 30;

#[derive(Default)]
pub(super) struct PaintRebuilds {
    pending: Option<String>,
    streak: u32,
}

impl PaintRebuilds {
    pub(super) fn before(&self, tree: &aqua_ui::tree::UiTree) -> (u64, u64) {
        (tree.layout_version(), tree.content_version())
    }

    pub(super) fn after(
        &mut self,
        tree: &aqua_ui::tree::UiTree,
        (layout, content): (u64, u64),
        what: &str,
    ) {
        if tree.layout_version() == layout && tree.content_version() != content {
            self.pending.get_or_insert_with(|| what.to_owned());
        }
    }

    pub(super) fn frame(&mut self) -> Option<String> {
        let Some(what) = self.pending.take() else {
            self.streak = 0;
            return None;
        };
        self.streak += 1;
        (self.streak == PAINT_REBUILD_STREAK).then(|| {
            format!(
                "aqua: {what} was rebuilt on {PAINT_REBUILD_STREAK} frames in a row only to change paint; \
                 animate it with a Timeline instead of rebuilding each frame"
            )
        })
    }
}

pub(super) struct WorkState {
    pub(super) frame: FrameWork,
    pub(super) window: Option<FrameWorkWindow>,
    pub(super) footprint_report: Option<Seconds>,
    pub(super) diagnostics: Vec<String>,
    pub(super) paint_rebuilds: PaintRebuilds,
}

impl WorkState {
    pub(super) fn new() -> Self {
        Self {
            frame: FrameWork::default(),
            window: None,
            footprint_report: std::env::var_os("AQUA_MEMORY_REPORT")
                .is_some_and(|value| value == "1")
                .then_some(0.0),
            diagnostics: Vec::new(),
            paint_rebuilds: PaintRebuilds::default(),
        }
    }
}

impl Runtime {
    pub fn set_frame_stats(&mut self, enabled: bool) {
        self.work.window = enabled.then(FrameWorkWindow::default);
    }

    pub fn take_diagnostics(&mut self) -> Vec<String> {
        std::mem::take(&mut self.work.diagnostics)
    }

    pub(super) fn report_work(&self) {
        if !probe::active() {
            return;
        }
        let work = self.work.frame;
        let count = |metric, value: usize| probe::count(metric, value as u64);
        count(Metric::Layouts, work.layouts);
        count(Metric::NodesMeasured, work.layout_nodes_measured);
        count(Metric::NodesCommitted, work.layout_nodes_committed);
        count(Metric::LayoutNodesVisited, work.layout_nodes_visited);
        count(Metric::NodesVisited, work.tree_nodes_visited);
        count(Metric::TextNodesChecked, work.text_nodes_checked);
        count(Metric::TextRunsShaped, work.text_runs_shaped);
        count(Metric::TextSourceBytes, work.text_source_bytes);
        count(Metric::SceneOpsEmitted, work.tree_scene_ops_emitted);
        count(Metric::SceneReused, usize::from(work.tree_scene_reused));
        count(Metric::ScenePatched, work.scene_items_reconciled);
    }

    #[must_use]
    pub fn frame_stats(&self) -> aqua_ui::tree::FrameStats {
        self.tree.last_stats()
    }

    #[must_use]
    pub fn frame_work(&self) -> FrameWork {
        self.work.frame
    }
}
