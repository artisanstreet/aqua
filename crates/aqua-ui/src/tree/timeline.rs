use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use aqua_core::{NodeId, Point};

use super::{NodeKind, UiTree};
use crate::style::Paint;

/// Retained tree plus layout engine. `aqua-ui` never touches GPU or windows:
///
/// - layout runs headless through Taffy;
/// - scene emission produces renderer-neutral [`DisplayItem`]s.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MotionGroups {
    pub opacity: bool,
    pub translate: bool,
}

pub(super) struct TimelineRun {
    pub(super) timeline: Rc<aqua_style::timeline::Timeline>,
    pub(super) rest: Paint,
    pub(super) started: Option<f64>,
    pub(super) done: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MotionPresentation {
    pub layers: HashMap<NodeId, Point>,
    pub translations: HashMap<NodeId, Point>,
    pub content_shifts: HashMap<NodeId, Point>,
    pub transparent: HashSet<NodeId>,
}

impl MotionPresentation {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
            && self.translations.is_empty()
            && self.content_shifts.is_empty()
            && self.transparent.is_empty()
    }
}

#[derive(Default)]
pub(super) struct TimelineState {
    pub(super) runs: HashMap<NodeId, TimelineRun>,
    clock: f64,
    reduced: bool,
    pub(super) presentation: MotionPresentation,
    pub(super) groups: HashMap<NodeId, MotionGroups>,
    pub(super) motion_declared: bool,
}

impl UiTree {
    #[must_use]
    pub fn has_motion_specs(&self) -> bool {
        self.timeline.motion_declared
    }

    #[must_use]
    pub fn motion_spec(&self, id: NodeId) -> Option<Rc<aqua_style::motion::MotionSpec>> {
        self.get(id).and_then(|rec| match &rec.kind {
            NodeKind::Box(content) => content.paint_ref().motion.clone(),
            _ => rec.paint().motion.clone(),
        })
    }

    pub fn set_motion_groups(&mut self, groups: HashMap<NodeId, MotionGroups>) -> bool {
        match self.timeline.groups == groups {
            true => false,
            false => {
                self.timeline.groups = groups;
                self.dirty.content_version += 1;
                self.invalidate_fill_changes();
                true
            }
        }
    }

    pub fn present_motion(&mut self, presentation: MotionPresentation) -> bool {
        if self.timeline.presentation == presentation {
            return false;
        }
        self.timeline.presentation = presentation;
        self.scene.last_hit.take();
        true
    }

    pub(super) fn timeline_paint(&self, id: NodeId) -> Option<Paint> {
        let run = self.timeline.runs.get(&id)?;
        let elapsed = match (run.done || self.timeline.reduced, run.started) {
            (true, _) => run.timeline.duration(),
            (false, Some(started)) => (self.timeline.clock - started) as f32,
            (false, None) => run.timeline.offset(),
        };
        let size = self.rect(id).map_or((0.0, 0.0), |rect| (rect.w, rect.h));
        Some(run.timeline.sample(&run.rest, size, elapsed))
    }

    pub fn advance_timelines(&mut self, now: f64, reduced: bool) -> bool {
        self.timeline.clock = now;
        self.timeline.reduced = reduced;
        let nodes = &self.nodes;
        self.timeline
            .runs
            .retain(|id, _| nodes.get(id.raw()).is_some());
        let running: Vec<NodeId> = self
            .timeline
            .runs
            .iter()
            .filter(|(_, run)| !run.done)
            .map(|(id, _)| *id)
            .collect();
        let mut animating = false;
        for id in running {
            let Some(run) = self.timeline.runs.get_mut(&id) else {
                continue;
            };
            let offset = f64::from(run.timeline.offset());
            let started = *run.started.get_or_insert(now - offset);
            run.done = reduced || run.timeline.finished((now - started) as f32);
            animating |= !run.done;
            if let Some(shown) = self.timeline_paint(id) {
                self.write_paint(id, shown);
            }
        }
        animating
    }

    #[must_use]
    pub fn timelines_running(&self) -> bool {
        self.timeline.runs.values().any(|run| !run.done)
    }
}
