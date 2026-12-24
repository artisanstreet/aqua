use aqua_core::NodeId;
use aqua_protocol::probe::{self, Metric};
use aqua_reactive::{GraphWork, Origin};
use aqua_ui::incremental::{FullEmission, FullLayout};
use aqua_ui::motion::Seconds;
use aqua_ui::program::NodeProperty;
use aqua_ui::{UiDiagnostic, UiTree};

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
    pub selection_order_updates: usize,
    pub selection_paints: usize,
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
        total.selection_order_updates += work.selection_order_updates;
        total.selection_paints += work.selection_paints;
        let total = *total;
        (now - self.started >= 1.0).then(|| {
            let line = format!(
                "aqua-work: builds={} scene_reused={} nodes_visited={} max_visited={} layouts={} measured={} committed={} layout_visited={} text_checked={} shaped={} src_bytes={} ops_emitted={} reconciled={} selection_orders={} selection_paints={}",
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
                total.selection_order_updates,
                total.selection_paints,
            );
            *self = Self::default();
            line
        })
    }
}

const PAINT_REBUILD_STREAK: u32 = 30;

#[derive(Clone, Copy)]
struct PaintRebuild {
    node: NodeId,
    origin: Origin,
}

#[derive(Default)]
pub(super) struct PaintRebuilds {
    pending: Option<PaintRebuild>,
    streak: u32,
}

impl PaintRebuilds {
    pub(super) fn before(&self, tree: &UiTree) -> (u64, u64) {
        (tree.layout_version(), tree.content_version())
    }

    pub(super) fn after(
        &mut self,
        tree: &UiTree,
        (layout, content): (u64, u64),
        node: NodeId,
        origin: Origin,
    ) {
        if tree.layout_version() == layout && tree.content_version() != content {
            self.pending.get_or_insert(PaintRebuild { node, origin });
        }
    }

    pub(super) fn frame(&mut self) -> Option<UiDiagnostic> {
        let Some(PaintRebuild { node, origin }) = self.pending.take() else {
            self.streak = 0;
            return None;
        };
        self.streak += 1;
        origin
            .at()
            .filter(|_| self.streak == PAINT_REBUILD_STREAK)
            .map(|at| UiDiagnostic::AnimatedByRebuild {
                node,
                property: NodeProperty::Paint,
                at,
            })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Work {
    pub elements_built: usize,
    pub elements_unchanged: usize,
    pub specs_changed: usize,
    pub rows_built: usize,
    pub keys_read: usize,
    pub items_compared: usize,
    pub nodes_bound: usize,
    pub nodes_visited: usize,
    pub nodes_measured: usize,
    pub nodes_committed: usize,
    pub text_bytes_shaped: usize,
    pub ops_emitted: usize,
    pub ops_sent: usize,
    pub scene_entries_touched: usize,
    pub semantics_nodes: usize,
    pub observers_run: usize,
    pub derives_run: usize,
    pub effects_run: usize,
    pub full_emission: Option<FullEmission>,
    pub full_layout: Option<FullLayout>,
}

pub(super) struct WorkStart {
    semantics_nodes: usize,
    text_bytes_shaped: usize,
}

pub(super) struct WorkState {
    pub(super) frame: FrameWork,
    pub(super) window: Option<FrameWorkWindow>,
    pub(super) footprint_report: Option<Seconds>,
    pub(super) reports: Vec<String>,
    pub(super) paint_rebuilds: PaintRebuilds,
    pub(super) scene_entries_touched: usize,
    pub(super) full_emission: Option<FullEmission>,
    last: Work,
    graph: GraphWork,
    ops_sent: usize,
}

impl WorkState {
    pub(super) fn new() -> Self {
        Self {
            frame: FrameWork::default(),
            window: None,
            footprint_report: std::env::var_os("AQUA_MEMORY_REPORT")
                .is_some_and(|value| value == "1")
                .then_some(0.0),
            reports: Vec::new(),
            paint_rebuilds: PaintRebuilds::default(),
            scene_entries_touched: 0,
            full_emission: None,
            last: Work::default(),
            graph: GraphWork::default(),
            ops_sent: 0,
        }
    }
}

impl Runtime {
    pub fn set_frame_stats(&mut self, enabled: bool) {
        self.work.window = enabled.then(FrameWorkWindow::default);
    }

    pub fn take_reports(&mut self) -> Vec<String> {
        std::mem::take(&mut self.work.reports)
    }

    #[must_use]
    pub fn last_work(&self) -> Work {
        let mut work = self.work.last;
        work.semantics_nodes += self.tree.work().semantics_nodes;
        work.ops_sent = self.frame.scene.ops_drained() - self.work.ops_sent;
        work
    }

    pub(super) fn begin_work(&mut self) -> WorkStart {
        self.tree.take_visited();
        self.tree.take_layout_visited();
        self.work.frame = FrameWork::default();
        self.work.scene_entries_touched = 0;
        self.work.full_emission = None;
        WorkStart {
            semantics_nodes: self.tree.work().semantics_nodes,
            text_bytes_shaped: self.fonts.lock().bytes_shaped(),
        }
    }

    pub(super) fn finish_work(&mut self, start: WorkStart) {
        self.work.frame.tree_nodes_visited = self.tree.take_visited();
        self.work.frame.layout_nodes_visited = self.tree.take_layout_visited();
        let selection = self.interaction.take_work();
        self.work.frame.selection_order_updates = selection.order_updates;
        self.work.frame.selection_paints = selection.paints;
        self.report_work();
        let tree = self.tree.take_work();
        let frame = self.work.frame;
        let graph = self.runtime.work();
        let before = std::mem::replace(&mut self.work.graph, graph);
        self.work.ops_sent = self.frame.scene.ops_drained();
        self.work.last = Work {
            elements_built: tree.elements_built,
            elements_unchanged: tree.elements_unchanged,
            specs_changed: tree.specs_changed,
            rows_built: tree.rows_built,
            keys_read: tree.keys_read,
            items_compared: tree.items_compared,
            nodes_bound: tree.nodes_bound,
            nodes_visited: frame.tree_nodes_visited + frame.layout_nodes_visited,
            nodes_measured: frame.layout_nodes_measured,
            nodes_committed: frame.layout_nodes_committed,
            text_bytes_shaped: self.fonts.lock().bytes_shaped() - start.text_bytes_shaped,
            ops_emitted: frame.tree_scene_ops_emitted,
            ops_sent: 0,
            scene_entries_touched: self.work.scene_entries_touched,
            semantics_nodes: tree.semantics_nodes - start.semantics_nodes,
            observers_run: tree.observers_run,
            derives_run: (graph.derives_run - before.derives_run) as usize,
            effects_run: (graph.effects_run - before.effects_run) as usize,
            full_emission: self.work.full_emission,
            full_layout: tree.full_layout,
        };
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
