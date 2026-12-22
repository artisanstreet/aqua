use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use aqua_core::{DisplayItem, NodeId, Rect};

use super::{NodeKind, UiTree};

/// Custom draw callback: committed logical bounds in, scene ops out.
pub type CanvasPaintCallback = Box<dyn Fn(Rect) -> Vec<DisplayItem>>;

pub type ContextCanvasPaintCallback = Box<dyn Fn(CanvasPaintContext<'_>) -> Vec<DisplayItem>>;

pub(super) enum CanvasPainter {
    Legacy(CanvasPaintCallback),
    Context(ContextCanvasPaintCallback),
    ScrollStable(CanvasPaintCallback),
}

pub(super) struct RegisteredCanvasPainter {
    pub(super) callback: CanvasPainter,
    pub(super) token: Rc<()>,
    refs: usize,
}

pub(super) struct DeferredCanvasAction {
    node: NodeId,
    painter: u64,
    token: Rc<()>,
    action: Box<dyn FnOnce()>,
}

pub struct CanvasPaintContext<'a> {
    pub bounds: Rect,
    pub clip: Rect,
    pub(super) node: NodeId,
    pub(super) painter: u64,
    pub(super) token: Rc<()>,
    pub(super) deferred: &'a RefCell<Vec<DeferredCanvasAction>>,
}

impl CanvasPaintContext<'_> {
    pub fn defer(&self, action: impl FnOnce() + 'static) {
        self.deferred.borrow_mut().push(DeferredCanvasAction {
            node: self.node,
            painter: self.painter,
            token: self.token.clone(),
            action: Box::new(action),
        });
    }
}

pub(super) struct CanvasState {
    pub(super) painters: HashMap<u64, RegisteredCanvasPainter>,
    next_painter: u64,
    pub(super) deferred_actions: RefCell<Vec<DeferredCanvasAction>>,
}

impl Default for CanvasState {
    fn default() -> Self {
        Self {
            painters: HashMap::new(),
            next_painter: 1,
            deferred_actions: RefCell::new(Vec::new()),
        }
    }
}

impl UiTree {
    pub(super) fn retain_painter(&mut self, pid: u64) {
        if let Some(entry) = self.canvas.painters.get_mut(&pid) {
            entry.refs += 1;
        }
    }

    pub(super) fn release_painter(&mut self, pid: u64) {
        if let Some(entry) = self.canvas.painters.get_mut(&pid) {
            entry.refs = entry.refs.saturating_sub(1);
            if entry.refs == 0 {
                self.canvas.painters.remove(&pid);
            }
        }
    }

    /// Register (or replace) the painter for a canvas node. Returns the
    /// painter id. The callback runs at emission with the committed bounds.
    pub fn set_canvas_painter(&mut self, id: NodeId, paint: CanvasPaintCallback) -> Option<u64> {
        self.set_registered_canvas_painter(id, CanvasPainter::Legacy(paint))
    }

    pub fn set_scroll_stable_canvas_painter(
        &mut self,
        id: NodeId,
        paint: CanvasPaintCallback,
    ) -> Option<u64> {
        self.set_registered_canvas_painter(id, CanvasPainter::ScrollStable(paint))
    }

    pub fn set_context_canvas_painter(
        &mut self,
        id: NodeId,
        paint: ContextCanvasPaintCallback,
    ) -> Option<u64> {
        self.set_registered_canvas_painter(id, CanvasPainter::Context(paint))
    }

    fn set_registered_canvas_painter(&mut self, id: NodeId, paint: CanvasPainter) -> Option<u64> {
        let rec = self.nodes.get(id.raw())?;
        let NodeKind::Canvas(c) = rec.kind else {
            return None;
        };
        let pid = c.painter.unwrap_or_else(|| {
            let p = self.canvas.next_painter;
            self.canvas.next_painter += 1;
            p
        });
        let refs = c
            .painter
            .and_then(|existing| self.canvas.painters.get(&existing).map(|entry| entry.refs))
            .unwrap_or(1);
        self.canvas.painters.insert(
            pid,
            RegisteredCanvasPainter {
                callback: paint,
                token: Rc::new(()),
                refs,
            },
        );
        if let Some(rec) = self.nodes.get_mut(id.raw()) {
            rec.plain_bindings = false;
            if let NodeKind::Canvas(ref mut c) = rec.kind {
                c.painter = Some(pid);
            }
            rec.dirty_paint = true;
        }
        self.touch_paint(id);
        Some(pid)
    }

    pub(crate) fn clear_canvas_painter(&mut self, id: NodeId) {
        let painter = match self.nodes.get_mut(id.raw()) {
            Some(record) => match &mut record.kind {
                NodeKind::Canvas(canvas) => canvas.painter.take(),
                _ => None,
            },
            None => None,
        };
        if let Some(painter) = painter {
            self.release_painter(painter);
            self.touch_paint(id);
        }
    }

    /// Emit painter-ordered scene ops for the committed layout. Records
    /// op counts into [`UiTree::last_stats`]; hosts compare
    /// [`UiTree::content_version`] across frames and skip re-emission (and
    /// the renderer's no-op-write elision skips unchanged nodes) instead of
    /// rebuilding scene state per frame.
    pub fn run_deferred_canvas_actions(&mut self) -> usize {
        let actions = std::mem::take(&mut *self.canvas.deferred_actions.borrow_mut());
        let mut delivered = 0;
        for item in actions {
            let live = self.get(item.node).is_some_and(|record| {
                matches!(&record.kind, NodeKind::Canvas(canvas) if canvas.painter == Some(item.painter))
            }) && self.canvas.painters.get(&item.painter).is_some_and(|painter| Rc::ptr_eq(&painter.token, &item.token));
            if live {
                (item.action)();
                delivered += 1;
            }
        }
        delivered
    }
}
