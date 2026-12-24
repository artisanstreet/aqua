use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use aqua_core::{NodeId, Point, RawId, Rect, Size};

use super::{NodeKind, UiTree};

pub type PrepaintCallback = Box<dyn Fn(&UiTree, NodeId)>;

pub type ObserveCallback = Box<dyn Fn(&UiTree, NodeId)>;

#[derive(Default)]
pub(super) struct ObserveState {
    pub(super) prepaints: HashMap<RawId, PrepaintCallback>,
    pub(super) observers: HashMap<RawId, ObserveCallback>,
    observer_order: RefCell<Option<(u64, Vec<NodeId>)>>,
    observed_version: Cell<Option<u64>>,
}

impl UiTree {
    pub fn set_canvas_prepaint(&mut self, id: NodeId, callback: PrepaintCallback) -> bool {
        if !self
            .get(id)
            .is_some_and(|node| matches!(node.kind, NodeKind::Canvas(_)))
        {
            return false;
        }
        self.observe.prepaints.insert(id.raw(), callback);
        self.invalidate_bindings(id);
        self.touch_paint(id);
        true
    }

    pub fn clear_canvas_prepaint(&mut self, id: NodeId) {
        self.observe.prepaints.remove(&id.raw());
    }

    pub fn set_canvas_observer(&mut self, id: NodeId, callback: ObserveCallback) -> bool {
        if !self
            .get(id)
            .is_some_and(|node| matches!(node.kind, NodeKind::Canvas(_)))
        {
            return false;
        }
        self.observe.observers.insert(id.raw(), callback);
        self.invalidate_bindings(id);
        self.observe.observer_order.get_mut().take();
        self.observe.observed_version.set(None);
        true
    }

    pub fn clear_canvas_observer(&mut self, id: NodeId) {
        if self.observe.observers.remove(&id.raw()).is_some() {
            self.observe.observer_order.get_mut().take();
        }
    }

    pub fn run_observers(&self) {
        if self.observe.observers.is_empty()
            || self.observe.observed_version.get() == Some(self.dirty.content_version)
        {
            return;
        }
        self.observe
            .observed_version
            .set(Some(self.dirty.content_version));
        let stale = self
            .observe
            .observer_order
            .borrow()
            .as_ref()
            .is_none_or(|(epoch, _)| *epoch != self.topology.structure_epoch);
        if stale {
            let ordered: Vec<NodeId> = self
                .traverse()
                .into_iter()
                .filter(|node| self.observe.observers.contains_key(&node.raw()))
                .collect();
            *self.observe.observer_order.borrow_mut() =
                Some((self.topology.structure_epoch, ordered));
        }
        let ordered = self
            .observe
            .observer_order
            .borrow()
            .as_ref()
            .map(|(_, nodes)| nodes.clone())
            .unwrap_or_default();
        for node in ordered {
            if let Some(callback) = self.observe.observers.get(&node.raw()) {
                self.count_work(|work| work.observers_run += 1);
                callback(self, node);
            }
        }
    }

    pub fn observe_clip(&self, node: NodeId) -> Rect {
        let viewport =
            Rect::from_origin_size(Point::ZERO, self.layout.last_viewport.unwrap_or(Size::ZERO));
        let mut clip = viewport;
        let mut cursor = Some(node);
        while let Some(id) = cursor {
            let Some(record) = self.get(id) else {
                break;
            };
            let clips = matches!(&record.kind, NodeKind::Box(b) if b.paint_ref().clip)
                || matches!(record.kind, NodeKind::Scroll(_))
                || (!matches!(&record.kind, NodeKind::Box(_)) && record.paint().clip);
            if clips && let Some(rect) = self.visual_rect(id) {
                clip = clip.intersect(rect);
            }
            if self.is_portal(id) {
                break;
            }
            cursor = record.parent;
        }
        clip
    }
}
