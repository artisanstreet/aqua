use std::cell::Cell;
use std::rc::Rc;

use aqua_core::Point;
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{
    AddEventListenerOptions, Event, EventTarget, HtmlCanvasElement, Node, ResizeObserver, Window,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Placement {
    pub(super) left: f64,
    pub(super) top: f64,
    pub(super) width: f64,
    pub(super) height: f64,
}

pub(super) struct CanvasBox {
    canvas: HtmlCanvasElement,
    cached: Cell<Option<Placement>>,
}

impl CanvasBox {
    pub(super) fn new(canvas: HtmlCanvasElement) -> Rc<Self> {
        Rc::new(Self {
            canvas,
            cached: Cell::new(None),
        })
    }

    pub(super) fn placement(&self) -> Placement {
        match self.cached.get() {
            Some(placement) => placement,
            None => {
                let rect = self.canvas.get_bounding_client_rect();
                let placement = Placement {
                    left: rect.left(),
                    top: rect.top(),
                    width: rect.width(),
                    height: rect.height(),
                };
                self.cached.set(Some(placement));
                placement
            }
        }
    }

    pub(super) fn invalidate(&self) {
        self.cached.set(None);
    }

    pub(super) fn point(&self, client_x: f64, client_y: f64) -> Point {
        let placement = self.placement();
        Point::new(
            (client_x - placement.left) as f32,
            (client_y - placement.top) as f32,
        )
    }
}

struct Watched {
    target: EventTarget,
    event: &'static str,
    handler: Closure<dyn FnMut(Event)>,
}

pub(super) struct PlacementWatch {
    listeners: Vec<Watched>,
    observer: ResizeObserver,
    _resized: Closure<dyn FnMut(JsValue)>,
}

impl PlacementWatch {
    pub(super) fn install(
        browser: &Window,
        canvas: &HtmlCanvasElement,
        canvas_box: &Rc<CanvasBox>,
        waker: crate::inbox::Waker,
    ) -> Result<Self, JsValue> {
        let window: EventTarget = browser.clone().unchecked_into();
        let mut targets = vec![(window.clone(), "resize"), (window, "scroll")];
        if let Some(visual) = browser.visual_viewport() {
            let visual: EventTarget = visual.unchecked_into();
            targets.push((visual.clone(), "resize"));
            targets.push((visual, "scroll"));
        }
        let options = AddEventListenerOptions::new();
        options.set_passive(true);
        options.set_capture(true);
        let listeners = targets
            .into_iter()
            .map(|(target, event)| {
                let watched = Rc::clone(canvas_box);
                let wake = waker.clone();
                let handler: Closure<dyn FnMut(Event)> = Closure::new(move |event: Event| {
                    let elsewhere = event
                        .target()
                        .and_then(|target| target.dyn_into::<Node>().ok())
                        .is_some_and(|scrolled| !scrolled.contains(Some(watched.canvas.as_ref())));
                    if !elsewhere {
                        watched.invalidate();
                        wake();
                    }
                });
                target
                    .add_event_listener_with_callback_and_add_event_listener_options(
                        event,
                        handler.as_ref().unchecked_ref(),
                        &options,
                    )
                    .map(|()| Watched {
                        target,
                        event,
                        handler,
                    })
            })
            .collect::<Result<Vec<_>, JsValue>>()?;
        let watched = Rc::clone(canvas_box);
        let resized: Closure<dyn FnMut(JsValue)> = Closure::new(move |_: JsValue| {
            watched.invalidate();
            waker();
        });
        let observer = ResizeObserver::new(resized.as_ref().unchecked_ref())?;
        observer.observe(canvas);
        Ok(Self {
            listeners,
            observer,
            _resized: resized,
        })
    }
}

impl Drop for PlacementWatch {
    fn drop(&mut self) {
        self.observer.disconnect();
        for watched in &self.listeners {
            if let Err(error) = watched.target.remove_event_listener_with_callback_and_bool(
                watched.event,
                watched.handler.as_ref().unchecked_ref(),
                true,
            ) {
                web_sys::console::error_1(&error);
            }
        }
    }
}
