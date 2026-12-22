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

impl UiTree {
    #[must_use]
    pub fn has_motion_specs(&self) -> bool {
        self.motion_declared
    }

    #[must_use]
    pub fn motion_spec(&self, id: NodeId) -> Option<Rc<aqua_style::motion::MotionSpec>> {
        self.get(id).and_then(|rec| match &rec.kind {
            NodeKind::Box(content) => content.paint_ref().motion.clone(),
            _ => rec.paint().motion.clone(),
        })
    }

    pub fn set_motion_groups(&mut self, groups: HashMap<NodeId, MotionGroups>) -> bool {
        match self.motion_groups == groups {
            true => false,
            false => {
                self.motion_groups = groups;
                self.content_version += 1;
                self.invalidate_fill_changes();
                true
            }
        }
    }

    pub fn present_motion(&mut self, presentation: MotionPresentation) -> bool {
        if self.motion_presentation == presentation {
            return false;
        }
        self.motion_presentation = presentation;
        self.last_hit.take();
        true
    }

    pub(super) fn timeline_paint(&self, id: NodeId) -> Option<Paint> {
        let run = self.timelines.get(&id)?;
        let elapsed = match (run.done || self.timelines_reduced, run.started) {
            (true, _) => run.timeline.duration(),
            (false, Some(started)) => (self.timeline_clock - started) as f32,
            (false, None) => run.timeline.offset(),
        };
        let size = self.rect(id).map_or((0.0, 0.0), |rect| (rect.w, rect.h));
        Some(run.timeline.sample(&run.rest, size, elapsed))
    }

    pub fn advance_timelines(&mut self, now: f64, reduced: bool) -> bool {
        self.timeline_clock = now;
        self.timelines_reduced = reduced;
        let nodes = &self.nodes;
        self.timelines.retain(|id, _| nodes.get(id.raw()).is_some());
        let running: Vec<NodeId> = self
            .timelines
            .iter()
            .filter(|(_, run)| !run.done)
            .map(|(id, _)| *id)
            .collect();
        let mut animating = false;
        for id in running {
            let Some(run) = self.timelines.get_mut(&id) else {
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
        self.timelines.values().any(|run| !run.done)
    }
}
