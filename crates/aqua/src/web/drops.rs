use std::cell::RefCell;
use std::rc::Rc;

use aqua_core::{
    InputEvent, Point, PointerButton, PointerDetail, PointerEvent, PointerKind, TouchTarget,
};
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Event, EventTarget};

use super::transfer::{describe, BrowserFile, DragEvent, Transfer};
use super::{clipboard, uri_list, Listener, State};
use crate::runtime::ExternalFileDrag;
use crate::Application;

pub(crate) struct PageDrop {
    pub(crate) at: Point,
    pub(crate) files: Vec<BrowserFile>,
    pub(crate) text: Option<String>,
    pub(crate) html: Option<String>,
    pub(crate) urls: Vec<String>,
}

type Receiver = Rc<dyn Fn(PageDrop)>;

thread_local! {
    static RECEIVER: RefCell<Option<Receiver>> = const { RefCell::new(None) };
}

pub(crate) fn listen(receiver: Receiver) {
    RECEIVER.set(Some(receiver));
}

fn receiver() -> Option<Receiver> {
    RECEIVER.with_borrow(Clone::clone)
}

impl PageDrop {
    fn of(at: Point, transfer: &Transfer) -> Result<Self, JsValue> {
        Ok(Self {
            at,
            files: transfer.files().all(),
            text: transfer.text("text/plain")?,
            html: transfer.text("text/html")?,
            urls: transfer
                .text("text/uri-list")?
                .map_or_else(Vec::new, |list| uri_list::urls(&list)),
        })
    }
}

enum Landing {
    App(Receiver),
    Field,
    Nowhere,
}

struct Hover {
    at: Point,
    files: bool,
    landing: Landing,
}

fn hover<A: Application>(state: &State<A>, event: &DragEvent, transfer: &Transfer) -> Hover {
    let outer = state
        .canvas_box
        .point(f64::from(event.client_x()), f64::from(event.client_y()));
    let at = state.aqua.zoom_of(state.id).inward_point(outer);
    let kinds: Vec<String> = transfer
        .types()
        .iter()
        .filter_map(|kind| kind.as_string())
        .collect();
    let carries = |wanted: &str| kinds.iter().any(|kind| kind == wanted);
    let files = carries("Files");
    let content = files || carries("text/plain") || carries("text/uri-list");
    let field = state.app.touch_target(state.id, at) == TouchTarget::Text;
    let landing = match (content, receiver()) {
        (false, _) => Landing::Nowhere,
        (true, Some(receiver)) if files || !field => Landing::App(receiver),
        (true, _) if field => Landing::Field,
        (true, _) => Landing::Nowhere,
    };
    Hover { at, files, landing }
}

fn external<A: Application>(state: &mut State<A>, drag: &ExternalFileDrag) {
    let id = state.id;
    let State { aqua, app, .. } = state;
    aqua.dispatch_attributed_input(app, id, true, |app, ctx| {
        app.on_external_file_drag(ctx, id, drag);
    });
    aqua.flush_output(app, id);
}

fn click<A: Application>(state: &mut State<A>, at: Point) {
    let pointer = |buttons| PointerEvent {
        contact: 0,
        kind: PointerKind::Mouse,
        position: at,
        buttons,
        detail: PointerDetail::NOT_REPORTED,
    };
    state.input(InputEvent::PointerDown(pointer(1), PointerButton::Primary));
    state.input(InputEvent::PointerUp(pointer(0), PointerButton::Primary));
}

pub(super) fn listeners<A: Application + 'static>(
    state: &Rc<RefCell<State<A>>>,
) -> Result<Vec<Listener>, JsValue> {
    let host = state.borrow().mirror.host();
    let target: EventTarget = host.clone().unchecked_into();
    let hovering = Rc::new(RefCell::new(false));
    let leave = {
        let hovering = Rc::clone(&hovering);
        move |state: &mut State<A>| {
            if hovering.replace(false) {
                external(state, &ExternalFileDrag::Exit);
            }
        }
    };
    let over = Listener::install(&target, "dragover", state, {
        let hovering = Rc::clone(&hovering);
        move |state, event: Event| {
            let event: &DragEvent = event.unchecked_ref();
            let Some(transfer) = event.data() else {
                return;
            };
            let hover = hover(state, event, &transfer);
            event.prevent_default();
            transfer.set_drop_effect(match hover.landing {
                Landing::App(_) | Landing::Field => "copy",
                Landing::Nowhere => "none",
            });
            if hover.files {
                let position = hover.at;
                let drag = match hovering.replace(true) {
                    true => ExternalFileDrag::Move { position },
                    false => ExternalFileDrag::Enter {
                        paths: Vec::new(),
                        position,
                    },
                };
                external(state, &drag);
            }
        }
    })?;
    let left = Listener::install(&target, "dragleave", state, {
        let leave = leave.clone();
        move |state, event: Event| {
            let inside = event
                .unchecked_ref::<DragEvent>()
                .related_target()
                .and_then(|related| related.dyn_into::<web_sys::Node>().ok())
                .is_some_and(|related| host.contains(Some(&related)));
            if !inside {
                leave(state);
            }
        }
    })?;
    let weak = Rc::downgrade(state);
    let dropped = Listener::install(&target, "drop", state, move |state, event: Event| {
        event.prevent_default();
        leave(state);
        let event: &DragEvent = event.unchecked_ref();
        let Some(transfer) = event.data() else {
            return;
        };
        let hover = hover(state, event, &transfer);
        let content = match PageDrop::of(hover.at, &transfer) {
            Ok(content) => content,
            Err(error) => {
                clipboard::report_read(describe(&error));
                return;
            }
        };
        match hover.landing {
            Landing::App(receive) => receive(content),
            Landing::Field => {
                click(
                    state,
                    state
                        .canvas_box
                        .point(f64::from(event.client_x()), f64::from(event.client_y())),
                );
                clipboard::insert_drop(state, &weak, content);
            }
            Landing::Nowhere => {}
        }
    })?;
    Ok(vec![over, left, dropped])
}
