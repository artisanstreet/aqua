use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use aqua_a11y::{
    dom_action_for_click, dom_node_key, parse_dom_node_key, DomElementSpec, DOM_LINK_ATTRIBUTE,
    DOM_NODE_ATTRIBUTE as NODE_ATTRIBUTE,
};
use aqua_core::{Key, Modifiers, NodeId, NumericRangeSemantics};
use aqua_graph::Extent;
use aqua_protocol::{
    A11yAction, A11yActionData, A11yActionRequest, A11yNode, AccessTreeUpdate, AquaWindowId,
    LogicalSize,
};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{
    CanvasRenderingContext2d, Document, Element, Event, FocusOptions, HtmlCanvasElement,
    HtmlElement, HtmlInputElement, MouseEvent,
};

use super::canvas_box::{CanvasBox, Placement};
use super::ime::FieldState;
use super::text_control::TextControl;
use super::viewport::client_scale;
use super::{Blocking, EventPhase, Listener};
use crate::inbox::{AquaUserEvent, Inbox};
use crate::runtime::AccessSink;
use crate::web_access_model::{
    child_origin, classify_click_action, classify_numeric_action, classify_scroll_key,
    compute_modal_domain, inline_content, is_interactive_node, is_void_tag, project_web_node,
    tag_for_role, Area, InlineContent, LiveAnnouncementTracker, Origin, TextLines,
};

const SCROLL_ATTRIBUTE: &str = "data-aqua-scroll";
const SPACER_ATTRIBUTE: &str = "data-aqua-spacer";
const TABBABLE: &str = "[tabindex=\"0\"]";

struct Actions {
    entries: RefCell<Vec<A11yActionRequest>>,
    inbox: Inbox,
    window: AquaWindowId,
}

impl Actions {
    fn push(&self, request: A11yActionRequest) {
        self.entries.borrow_mut().push(request);
        self.inbox.post(AquaUserEvent::A11yActions(self.window));
    }
}

pub(super) struct DomMirror {
    shared: Rc<RefCell<Mirror>>,
    syncing_focus: Rc<Cell<bool>>,
}

pub(super) struct MirrorHandle {
    shared: Rc<RefCell<Mirror>>,
    syncing_focus: Rc<Cell<bool>>,
    handled: Rc<Cell<Option<Activation>>>,
}

#[derive(Clone, Copy)]
enum Activation {
    Keyboard,
    Pointer(i32),
}

impl Activation {
    fn matches(self, click: &Event) -> bool {
        let Some(mouse) = click.dyn_ref::<MouseEvent>() else {
            return false;
        };
        match self {
            Self::Keyboard => mouse.detail() == 0,
            Self::Pointer(id) => {
                mouse.detail() > 0
                    && click
                        .dyn_ref::<web_sys::PointerEvent>()
                        .is_none_or(|pointer| pointer.pointer_id() == id)
            }
        }
    }
}

struct AnnouncerChannel {
    container: HtmlElement,
    slots: [HtmlElement; 2],
    next_slot: usize,
}

impl AnnouncerChannel {
    fn new(document: &Document, channel: &str, role: &str, live: &str) -> Result<Self, JsValue> {
        let container: HtmlElement = document.create_element("div")?.unchecked_into();
        container.set_attribute("data-aqua-announcer", channel)?;
        container.set_attribute("role", role)?;
        container.set_attribute("aria-live", live)?;
        container.set_attribute("aria-atomic", "true")?;
        container.set_attribute(
            "style",
            "position:fixed;width:1px;height:1px;overflow:hidden;clip-path:inset(50%);white-space:nowrap;pointer-events:none",
        )?;
        let slot_a: HtmlElement = document.create_element("div")?.unchecked_into();
        let slot_b: HtmlElement = document.create_element("div")?.unchecked_into();
        container.append_child(&slot_a)?;
        container.append_child(&slot_b)?;
        Ok(Self {
            container,
            slots: [slot_a, slot_b],
            next_slot: 0,
        })
    }

    fn flush(&mut self, document: &Document, messages: &[String]) -> Result<(), JsValue> {
        if messages.is_empty() {
            return Ok(());
        }
        let active_idx = self.next_slot;
        let inactive_idx = 1 - active_idx;
        self.next_slot = inactive_idx;

        self.slots[inactive_idx].set_text_content(None);
        let active = &self.slots[active_idx];
        active.set_text_content(None);

        if messages.len() == 1 {
            active.set_text_content(Some(&messages[0]));
        } else {
            for message in messages {
                let entry = document.create_element("div")?;
                entry.set_text_content(Some(message));
                active.append_child(&entry)?;
            }
        }
        Ok(())
    }

    fn remove(&self) {
        self.container.remove();
    }
}

#[derive(Clone, Copy, PartialEq)]
struct LayerPlacement {
    canvas: Placement,
    pixels: Extent,
}

impl LayerPlacement {
    fn density(self) -> (f64, f64) {
        (
            f64::from(self.pixels.width.max(1)) / self.canvas.width.max(1.0),
            f64::from(self.pixels.height.max(1)) / self.canvas.height.max(1.0),
        )
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Context {
    parent: Option<NodeId>,
    origin: Origin,
    in_modal_domain: bool,
    density: (f64, f64),
}

struct Applied {
    node: A11yNode,
    context: Context,
    spec: DomElementSpec,
    style: String,
    inline: Vec<InlineContent>,
}

struct Visit {
    node: NodeId,
    parent: Option<NodeId>,
    origin: Origin,
    parent_is_new: bool,
}

struct MeasureCache {
    last_font_bits: Option<u32>,
    previous: HashMap<(u32, String), f32>,
    current: HashMap<(u32, String), f32>,
}

impl MeasureCache {
    fn new() -> Self {
        Self {
            last_font_bits: None,
            previous: HashMap::new(),
            current: HashMap::new(),
        }
    }

    fn width(&mut self, context: &CanvasRenderingContext2d, size: f32, text: &str) -> f32 {
        let bits = size.to_bits();
        if let Some(&width) = self.current.get(&(bits, text.to_owned())) {
            return width;
        }
        if let Some(width) = self.previous.remove(&(bits, text.to_owned())) {
            self.current.insert((bits, text.to_owned()), width);
            return width;
        }
        if self.last_font_bits != Some(bits) {
            context.set_font(&format!("{size}px sans-serif"));
            self.last_font_bits = Some(bits);
        }
        let width = context
            .measure_text(text)
            .map_or(0.0, |metrics| metrics.width() as f32);
        self.current.insert((bits, text.to_owned()), width);
        width
    }

    fn finish_frame(&mut self) {
        self.previous = std::mem::take(&mut self.current);
    }
}

struct Mirror {
    document: Document,
    host: HtmlElement,
    canvas: HtmlCanvasElement,
    frame: HtmlElement,
    motion: HtmlElement,
    layer: HtmlElement,
    polite_announcer: AnnouncerChannel,
    assertive_announcer: AnnouncerChannel,
    measure: CanvasRenderingContext2d,
    measure_cache: RefCell<MeasureCache>,
    elements: HashMap<NodeId, Element>,
    applied: HashMap<NodeId, Applied>,
    touched: Rc<RefCell<HashSet<NodeId>>>,
    editing: Rc<Cell<Option<NodeId>>>,
    multiline: HashSet<NodeId>,
    canvas_box: Rc<CanvasBox>,
    placed: Option<LayerPlacement>,
    cached_numeric: Rc<RefCell<HashMap<NodeId, NumericRangeSemantics>>>,
    cached_text: Rc<RefCell<HashMap<NodeId, String>>>,
    cached_scroll: Rc<RefCell<HashMap<NodeId, (f64, f64)>>>,
    live_announcer: LiveAnnouncementTracker,
    actions: Rc<Actions>,
    syncing_scroll: Rc<Cell<bool>>,
    focus: Option<NodeId>,
    has_modal: bool,
    listeners: Vec<Listener>,
}

impl DomMirror {
    pub(super) fn install(
        canvas: &HtmlCanvasElement,
        canvas_box: Rc<CanvasBox>,
        inbox: Inbox,
        window: AquaWindowId,
    ) -> Result<(Self, MirrorHandle), JsValue> {
        let document = canvas
            .owner_document()
            .ok_or_else(|| JsValue::from_str("the canvas has no document"))?;
        let parent = canvas
            .parent_element()
            .ok_or_else(|| JsValue::from_str("the canvas has no parent"))?;

        let host: HtmlElement = document.create_element("div")?.unchecked_into();
        host.set_attribute("data-aqua-host", "")?;
        host.set_attribute("style", "display:contents")?;
        parent.insert_before(&host, Some(canvas.as_ref()))?;
        host.append_child(canvas.as_ref())?;

        let frame: HtmlElement = document.create_element("div")?.unchecked_into();
        frame.set_attribute(
            "style",
            "position:fixed;left:0;top:0;width:1px;height:1px;pointer-events:none;z-index:1",
        )?;
        let motion: HtmlElement = document.create_element("div")?.unchecked_into();
        motion.set_attribute("aria-hidden", "true")?;
        motion.set_attribute("inert", "")?;
        motion.set_attribute(
            "style",
            "position:absolute;left:0;top:0;width:0;height:0;overflow:hidden;pointer-events:none;contain:strict",
        )?;
        let layer: HtmlElement = document.create_element("div")?.unchecked_into();
        layer.set_attribute("data-aqua-mirror", "")?;
        layer.set_attribute(
            "style",
            "position:absolute;left:0;top:0;width:0;height:0;overflow:hidden;pointer-events:none;touch-action:none;user-select:none;-webkit-user-select:none;-webkit-touch-callout:none;-webkit-tap-highlight-color:transparent;color:transparent;-webkit-text-fill-color:transparent;contain:strict",
        )?;

        let polite_announcer = AnnouncerChannel::new(&document, "polite", "status", "polite")?;
        let assertive_announcer =
            AnnouncerChannel::new(&document, "assertive", "alert", "assertive")?;

        frame.append_child(&motion)?;
        frame.append_child(&layer)?;
        host.append_child(&frame)?;
        host.append_child(&polite_announcer.container)?;
        host.append_child(&assertive_announcer.container)?;

        let measure: CanvasRenderingContext2d = document
            .create_element("canvas")?
            .unchecked_into::<HtmlCanvasElement>()
            .get_context("2d")?
            .ok_or_else(|| JsValue::from_str("no 2d context to measure mirrored text"))?
            .unchecked_into();

        let actions = Rc::new(Actions {
            entries: RefCell::new(Vec::new()),
            inbox,
            window,
        });
        let cached_numeric: Rc<RefCell<HashMap<NodeId, NumericRangeSemantics>>> =
            Rc::new(RefCell::new(HashMap::new()));
        let cached_text: Rc<RefCell<HashMap<NodeId, String>>> =
            Rc::new(RefCell::new(HashMap::new()));
        let cached_scroll: Rc<RefCell<HashMap<NodeId, (f64, f64)>>> =
            Rc::new(RefCell::new(HashMap::new()));
        let syncing_focus = Rc::new(Cell::new(false));
        let syncing_scroll = Rc::new(Cell::new(false));
        let handled = Rc::new(Cell::new(None::<Activation>));
        let touched: Rc<RefCell<HashSet<NodeId>>> = Rc::new(RefCell::new(HashSet::new()));
        let editing = Rc::new(Cell::new(None));

        let mut listeners = Vec::with_capacity(6);
        let listen = |event, phase, handler| {
            Listener::register(&layer, event, phase, Blocking::Cancelable, handler)
        };

        let on_focusin = Closure::<dyn FnMut(Event)>::new({
            let actions = Rc::clone(&actions);
            let syncing_focus = Rc::clone(&syncing_focus);
            move |event: Event| {
                if syncing_focus.get() {
                    return;
                }
                let Some((element, node)) = resolve_node(&event) else {
                    return;
                };
                actions.push(A11yActionRequest {
                    node,
                    action: A11yAction::Focus,
                    data: A11yActionData::None,
                });
                let in_scroll_region = element
                    .parent_element()
                    .and_then(|parent| {
                        parent
                            .closest(&format!("[{SCROLL_ATTRIBUTE}]"))
                            .ok()
                            .flatten()
                    })
                    .is_some();
                if in_scroll_region {
                    actions.push(A11yActionRequest {
                        node,
                        action: A11yAction::ScrollIntoView,
                        data: A11yActionData::None,
                    });
                }
            }
        });
        listeners.push(listen("focusin", EventPhase::Bubble, on_focusin)?);

        let on_click = Closure::<dyn FnMut(Event)>::new({
            let actions = Rc::clone(&actions);
            let handled = Rc::clone(&handled);
            let touched = Rc::clone(&touched);
            move |event: Event| {
                let Some((element, node)) = resolve_node(&event) else {
                    return;
                };
                touched.borrow_mut().insert(node);
                event.prevent_default();
                if handled.get().is_some_and(|input| input.matches(&event)) {
                    return;
                }
                if let Some(index) = event
                    .target()
                    .and_then(|target| target.dyn_into::<Element>().ok())
                    .and_then(|element| element.get_attribute(DOM_LINK_ATTRIBUTE))
                {
                    if let Some(request) = dom_action_for_click(&dom_node_key(node), Some(&index)) {
                        actions.push(request);
                    }
                    return;
                }
                let expanded = element.get_attribute("aria-expanded");
                let action = classify_click_action(expanded.as_deref());
                actions.push(A11yActionRequest {
                    node,
                    action,
                    data: A11yActionData::None,
                });
            }
        });
        listeners.push(listen("click", EventPhase::Bubble, on_click)?);

        for event_name in ["input", "change"] {
            let actions = Rc::clone(&actions);
            let cached_numeric = Rc::clone(&cached_numeric);
            let cached_text = Rc::clone(&cached_text);
            let touched = Rc::clone(&touched);
            let editing = Rc::clone(&editing);
            let on_value = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
                let Some((element, node)) = resolve_node(&event) else {
                    return;
                };
                if editing.get() == Some(node) {
                    return;
                }
                touched.borrow_mut().insert(node);
                if let Some(control) = TextControl::of(&element) {
                    let value = control.value();
                    let known = cached_text.borrow_mut().insert(node, value.clone());
                    if known.as_ref() != Some(&value) {
                        actions.push(A11yActionRequest {
                            node,
                            action: A11yAction::SetValue,
                            data: A11yActionData::Value(value),
                        });
                    }
                    return;
                }
                let next = element
                    .dyn_ref::<HtmlInputElement>()
                    .filter(|input| input.type_() == "range")
                    .and_then(|input| input.value().parse::<f64>().ok());
                let previous = cached_numeric.borrow().get(&node).copied();
                if let Some(next) = next
                    && let Some((action, data)) = classify_numeric_action(previous, next)
                {
                    if let Some(entry) = cached_numeric.borrow_mut().get_mut(&node) {
                        entry.value = next;
                    }
                    actions.push(A11yActionRequest { node, action, data });
                }
            });
            listeners.push(listen(event_name, EventPhase::Bubble, on_value)?);
        }

        let on_contextmenu = Closure::<dyn FnMut(Event)>::new({
            let actions = Rc::clone(&actions);
            move |event: Event| {
                let Some((_element, node)) = resolve_node(&event) else {
                    return;
                };
                let shift = event
                    .dyn_ref::<MouseEvent>()
                    .is_some_and(MouseEvent::shift_key);
                if !shift {
                    event.prevent_default();
                }
                actions.push(A11yActionRequest {
                    node,
                    action: A11yAction::ShowContextMenu,
                    data: A11yActionData::None,
                });
            }
        });
        listeners.push(listen("contextmenu", EventPhase::Bubble, on_contextmenu)?);

        let on_scroll = Closure::<dyn FnMut(Event)>::new({
            let actions = Rc::clone(&actions);
            let cached_scroll = Rc::clone(&cached_scroll);
            let syncing_scroll = Rc::clone(&syncing_scroll);
            let touched = Rc::clone(&touched);
            move |event: Event| {
                if syncing_scroll.get() {
                    return;
                }
                let Some(element) = event
                    .target()
                    .and_then(|target| target.dyn_into::<Element>().ok())
                else {
                    return;
                };
                if !element.has_attribute(SCROLL_ATTRIBUTE) {
                    return;
                }
                let Some(node) = element
                    .get_attribute(NODE_ATTRIBUTE)
                    .and_then(|key| parse_dom_node_key(&key))
                else {
                    return;
                };
                let x = f64::from(element.scroll_left());
                let y = f64::from(element.scroll_top());
                let unchanged = cached_scroll
                    .borrow()
                    .get(&node)
                    .is_some_and(|&(px, py)| (px - x).abs() <= 0.5 && (py - y).abs() <= 0.5);
                if unchanged {
                    return;
                }
                cached_scroll.borrow_mut().insert(node, (x, y));
                touched.borrow_mut().insert(node);
                actions.push(A11yActionRequest {
                    node,
                    action: A11yAction::SetScrollOffset,
                    data: A11yActionData::ScrollOffset { x, y },
                });
            }
        });
        listeners.push(listen("scroll", EventPhase::Capture, on_scroll)?);

        let shared = Rc::new(RefCell::new(Mirror {
            document,
            host,
            canvas: canvas.clone(),
            frame,
            motion,
            layer,
            polite_announcer,
            assertive_announcer,
            measure,
            measure_cache: RefCell::new(MeasureCache::new()),
            elements: HashMap::new(),
            applied: HashMap::new(),
            touched,
            editing,
            multiline: HashSet::new(),
            canvas_box,
            placed: None,
            cached_numeric,
            cached_text,
            cached_scroll,
            live_announcer: LiveAnnouncementTracker::default(),
            actions,
            syncing_scroll,
            focus: None,
            has_modal: false,
            listeners,
        }));
        Ok((
            Self {
                shared: Rc::clone(&shared),
                syncing_focus: Rc::clone(&syncing_focus),
            },
            MirrorHandle {
                shared,
                syncing_focus,
                handled,
            },
        ))
    }
}

impl MirrorHandle {
    pub(super) fn host(&self) -> HtmlElement {
        self.shared.borrow().host.clone()
    }

    pub(super) fn motion(&self) -> HtmlElement {
        self.shared.borrow().motion.clone()
    }

    pub(super) fn layer(&self) -> HtmlElement {
        self.shared.borrow().layer.clone()
    }

    pub(super) fn over_scroller(event: &Event) -> bool {
        event.target().is_some_and(|target| {
            target.dyn_ref::<Element>().is_some_and(|element| {
                element
                    .closest(&format!("[{SCROLL_ATTRIBUTE}]"))
                    .expect("invariant: the mirror scroll selector is valid")
                    .is_some()
            })
        })
    }

    pub(super) fn is_syncing_focus(&self) -> bool {
        self.syncing_focus.get()
    }

    pub(super) fn handled_key(&self) {
        self.handled.set(Some(Activation::Keyboard));
    }

    pub(super) fn expire_key(&self) {
        if matches!(self.handled.get(), Some(Activation::Keyboard)) {
            self.handled.set(None);
        }
    }

    pub(super) fn begin_pointer(&self) {
        self.handled.set(None);
    }

    pub(super) fn handled_pointer(&self, id: i32) {
        self.handled.set(Some(Activation::Pointer(id)));
    }

    pub(super) fn finish_click(&self, click: &MouseEvent) -> bool {
        if self.handled.get().is_some_and(|input| input.matches(click)) {
            self.handled.set(None);
            true
        } else {
            false
        }
    }

    pub(super) fn focused_control(&self) -> Option<(NodeId, TextControl)> {
        let mirror = self.shared.borrow();
        let id = mirror.focus?;
        let control = mirror.elements.get(&id).and_then(TextControl::of)?;
        Some((id, control))
    }

    pub(super) fn edit(&self, node: NodeId, lines: TextLines) -> Option<TextControl> {
        let mut mirror = self.shared.borrow_mut();
        mirror.editing.set(Some(node));
        if lines == TextLines::Multiple {
            self.syncing_focus.set(true);
            let swapped = mirror.make_multiline(node);
            self.syncing_focus.set(false);
            match swapped {
                Ok(Some(area)) => focus_without_scroll(&area, &self.syncing_focus),
                Ok(None) => {}
                Err(error) => web_sys::console::warn_1(&error),
            }
        }
        mirror.elements.get(&node).and_then(TextControl::of)
    }

    pub(super) fn stop_editing(&self) {
        let mirror = self.shared.borrow();
        if let Some(node) = mirror.editing.take() {
            mirror.touched.borrow_mut().insert(node);
        }
    }

    pub(super) fn show_field(&self, control: &TextControl, field: &FieldState) {
        let mirror = self.shared.borrow();
        if let Some(node) = mirror.editing.get() {
            mirror
                .cached_text
                .borrow_mut()
                .insert(node, field.value.clone());
        }
        if let Err(error) = control.show(field) {
            web_sys::console::warn_1(&error);
        }
    }

    pub(super) fn focus_control_at(&self, x: f32, y: f32) {
        let control = {
            let mirror = self.shared.borrow();
            mirror
                .document
                .element_from_point(x, y)
                .filter(|element| mirror.layer.contains(Some(element.as_ref())))
                .filter(|element| mirror.document.active_element().as_ref() != Some(element))
                .filter(|element| TextControl::of(element).is_some())
        };
        if let Some(element) = control {
            focus_without_scroll(element.unchecked_ref(), &self.syncing_focus);
        }
    }

    pub(super) fn place_layer(&self) {
        if let Err(error) = self.shared.borrow_mut().place_layer() {
            web_sys::console::warn_1(&error);
        }
    }

    pub(super) fn tab_leaves_app(&self, backwards: bool) -> bool {
        let mirror = self.shared.borrow();
        if mirror.has_modal {
            return false;
        }
        let Some(active) = mirror.document.active_element() else {
            return false;
        };
        let tabbable = mirror
            .layer
            .query_selector_all(TABBABLE)
            .expect("invariant: the tabbable selector is valid");
        let edge = match backwards {
            true => tabbable.item(0),
            false => tabbable.item(tabbable.length().saturating_sub(1)),
        };
        edge.is_some_and(|edge| active.is_same_node(Some(&edge)))
    }

    pub(super) fn dispatch_scroll_key(&self, key: &Key, modifiers: Modifiers) -> bool {
        let Some(direction) = classify_scroll_key(key, modifiers) else {
            return false;
        };
        let mirror = self.shared.borrow();
        let Some(active) = mirror.document.active_element() else {
            return false;
        };
        let Some(scroll_el) = active
            .closest(&format!("[{SCROLL_ATTRIBUTE}]"))
            .ok()
            .flatten()
        else {
            return false;
        };
        let Some(node) = scroll_el
            .get_attribute(NODE_ATTRIBUTE)
            .and_then(|key| parse_dom_node_key(&key))
        else {
            return false;
        };
        mirror.actions.push(A11yActionRequest {
            node,
            action: A11yAction::Scroll(direction),
            data: A11yActionData::None,
        });
        true
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        self.listeners.clear();
        if let Some(parent) = self.host.parent_node()
            && let Err(error) = parent.insert_before(self.canvas.as_ref(), Some(self.host.as_ref()))
        {
            web_sys::console::error_1(&error);
        }
        self.frame.remove();
        self.polite_announcer.remove();
        self.assertive_announcer.remove();
        self.host.remove();
    }
}

impl AccessSink for DomMirror {
    fn needs_snapshot(&self) -> bool {
        true
    }

    fn connected(&self) -> bool {
        true
    }

    fn apply(&mut self, update: &AccessTreeUpdate) {
        let applied = self.shared.borrow_mut().apply(update);
        match applied {
            Ok(Some(element)) => focus_without_scroll(&element, &self.syncing_focus),
            Ok(None) => {}
            Err(error) => web_sys::console::warn_1(&error),
        }
    }

    fn drain_actions(&mut self) -> Vec<A11yActionRequest> {
        self.shared.borrow().actions.entries.take()
    }
}

impl Mirror {
    fn place_layer(&mut self) -> Result<LayerPlacement, JsValue> {
        let placement = LayerPlacement {
            canvas: self.canvas_box.placement(),
            pixels: Extent::new(self.canvas.width(), self.canvas.height()),
        };
        if self.placed == Some(placement) {
            return Ok(placement);
        }
        let LayerPlacement { canvas, pixels } = placement;
        let (x, y) = client_scale(LogicalSize::new(canvas.width, canvas.height), pixels);
        let frame = self.frame.get_bounding_client_rect();
        if frame.width() <= 0.0 || frame.height() <= 0.0 {
            self.placed = None;
            return Ok(placement);
        }
        let left = (canvas.left - frame.left()) / frame.width();
        let top = (canvas.top - frame.top()) / frame.height();
        let (x, y) = (x / frame.width(), y / frame.height());
        for layer in [&self.motion, &self.layer] {
            let style = layer.style();
            style.set_property("left", &px(left))?;
            style.set_property("top", &px(top))?;
            style.set_property("width", &px(f64::from(pixels.width)))?;
            style.set_property("height", &px(f64::from(pixels.height)))?;
            style.set_property("transform-origin", "0 0")?;
            style.set_property("transform", &format!("scale({x}, {y})"))?;
        }
        self.placed = Some(placement);
        Ok(placement)
    }

    fn apply(&mut self, update: &AccessTreeUpdate) -> Result<Option<HtmlElement>, JsValue> {
        let density = self.place_layer()?.density();
        let (has_modal, outside_modal) = compute_modal_domain(update);
        self.has_modal = has_modal;
        self.live_announcer.begin_frame();
        let touched = self.touched.take();

        let nodes: HashMap<NodeId, &A11yNode> = update
            .nodes
            .iter()
            .map(|node| (node.semantic.node, node))
            .collect();
        let mut live = HashSet::with_capacity(nodes.len());
        let mut unordered = HashSet::new();
        let mut scrolled = Vec::new();
        let mut stack = vec![Visit {
            node: update.root,
            parent: None,
            origin: Origin::default(),
            parent_is_new: false,
        }];
        while let Some(visit) = stack.pop() {
            let id = visit.node;
            let Some(node) = nodes.get(&id).copied() else {
                continue;
            };
            if !live.insert(id) {
                continue;
            }
            let context = Context {
                parent: visit.parent,
                origin: visit.origin,
                in_modal_domain: !outside_modal.contains(&id),
                density,
            };
            let mut is_new = false;
            let unchanged = !visit.parent_is_new
                && !touched.contains(&id)
                && self
                    .applied
                    .get(&id)
                    .is_some_and(|applied| applied.context == context && applied.node == *node);
            if !unchanged {
                let (element, created) = self.element(id, node)?;
                is_new = created;
                let previous = self.applied.remove(&id);
                let rehomed = visit.parent_is_new
                    || previous
                        .as_ref()
                        .is_none_or(|previous| previous.context.parent != visit.parent);
                if rehomed {
                    let container: &Element =
                        match visit.parent.and_then(|parent| self.elements.get(&parent)) {
                            Some(parent) => parent,
                            None => self.layer.as_ref(),
                        };
                    container.append_child(&element)?;
                    unordered.extend(visit.parent);
                }
                let applied = self.paint(&element, node, context, previous.as_ref())?;
                let children_moved = previous.as_ref().is_none_or(|previous| {
                    previous.node.children != node.children
                        || previous.inline.len() != applied.inline.len()
                });
                if children_moved {
                    unordered.insert(id);
                }
                let scroll_moved = previous
                    .as_ref()
                    .is_none_or(|previous| previous.node.scroll != node.scroll)
                    || previous
                        .as_ref()
                        .is_none_or(|previous| previous.inline != applied.inline)
                    || touched.contains(&id);
                if node.semantic.scroll.is_some() && scroll_moved {
                    scrolled.push((id, element));
                }
                self.applied.insert(id, applied);
            }
            match node.semantic.live {
                Some(politeness) => self.live_announcer.observe(id, politeness, spoken(node)),
                None => self.live_announcer.remove(id),
            }
            let origin = child_origin(node, visit.origin);
            stack.extend(node.children.iter().rev().map(|child| Visit {
                node: *child,
                parent: Some(id),
                origin,
                parent_is_new: is_new,
            }));
        }
        let stale: Vec<NodeId> = self
            .elements
            .keys()
            .filter(|id| !live.contains(id))
            .copied()
            .collect();
        for id in stale {
            if let Some(element) = self.elements.remove(&id) {
                element.remove();
            }
            self.applied.remove(&id);
            self.multiline.remove(&id);
            self.cached_numeric.borrow_mut().remove(&id);
            self.cached_text.borrow_mut().remove(&id);
            self.cached_scroll.borrow_mut().remove(&id);
            self.live_announcer.remove(id);
        }
        for id in unordered {
            self.order(id, &nodes)?;
        }
        for (id, element) in scrolled {
            let offset = nodes[&id].scroll;
            self.cached_scroll
                .borrow_mut()
                .insert(id, (f64::from(offset.x), f64::from(offset.y)));
            self.syncing_scroll.set(true);
            element.set_scroll_left(offset.x.round() as i32);
            element.set_scroll_top(offset.y.round() as i32);
            self.syncing_scroll.set(false);
        }
        self.measure_cache.borrow_mut().finish_frame();

        let flush = self.live_announcer.flush();
        self.polite_announcer.flush(&self.document, &flush.polite)?;
        self.assertive_announcer
            .flush(&self.document, &flush.assertive)?;

        let focus_changed = self.focus != Some(update.focus);
        self.focus = Some(update.focus);
        let focus_target =
            if focus_changed || self.needs_focus_sync(update.focus, &nodes, &outside_modal) {
                self.focus_element_for(update.focus, &nodes, &outside_modal)
            } else {
                None
            };
        Ok(focus_target)
    }

    fn needs_focus_sync(
        &self,
        focus: NodeId,
        nodes: &HashMap<NodeId, &A11yNode>,
        outside_modal: &HashSet<NodeId>,
    ) -> bool {
        let Some(node) = nodes.get(&focus) else {
            return false;
        };
        if !node.semantic.focusable || node.semantic.disabled || outside_modal.contains(&focus) {
            return false;
        }
        let Some(element) = self.elements.get(&focus) else {
            return false;
        };
        let Some(active) = self.document.active_element() else {
            return false;
        };
        self.host.contains(Some(active.as_ref())) && &active != element
    }

    fn focus_element_for(
        &self,
        focus: NodeId,
        nodes: &HashMap<NodeId, &A11yNode>,
        outside_modal: &HashSet<NodeId>,
    ) -> Option<HtmlElement> {
        let node = nodes.get(&focus)?;
        if !node.semantic.focusable || node.semantic.disabled || outside_modal.contains(&focus) {
            return None;
        }
        let element = self.elements.get(&focus)?;
        if self.document.active_element().as_ref() == Some(element) {
            return None;
        }
        element.clone().dyn_into::<HtmlElement>().ok()
    }

    fn order(&self, id: NodeId, nodes: &HashMap<NodeId, &A11yNode>) -> Result<(), JsValue> {
        let (Some(node), Some(element), Some(applied)) = (
            nodes.get(&id),
            self.elements.get(&id),
            self.applied.get(&id),
        ) else {
            return Ok(());
        };
        let mounted = node
            .children
            .iter()
            .filter_map(|child| self.elements.get(child));
        let siblings = element.children();
        for (index, child) in mounted.enumerate() {
            let current = siblings.item((applied.inline.len() + index) as u32);
            if current.as_ref() != Some(child) {
                element.insert_before(child, current.as_ref().map(AsRef::as_ref))?;
            }
        }
        Ok(())
    }

    fn element(&mut self, id: NodeId, node: &A11yNode) -> Result<(Element, bool), JsValue> {
        let tag = tag_for_role(&node.semantic.role, self.lines(node));
        if let Some(existing) = self.elements.get(&id)
            && self.applied.contains_key(&id)
            && existing.tag_name().eq_ignore_ascii_case(tag)
        {
            return Ok((existing.clone(), false));
        }
        let element = self.document.create_element(tag)?;
        element.set_attribute(NODE_ATTRIBUTE, &dom_node_key(id))?;
        if let Some(previous) = self.elements.insert(id, element.clone()) {
            previous.remove();
            self.applied.remove(&id);
        }
        Ok((element, true))
    }

    fn paint(
        &self,
        element: &Element,
        node: &A11yNode,
        context: Context,
        previous: Option<&Applied>,
    ) -> Result<Applied, JsValue> {
        let semantic = &node.semantic;
        let style = element_style(node, context);
        if previous.is_none_or(|previous| previous.style != style) {
            element.set_attribute("style", &style)?;
        }
        let spec = project_web_node(node, context.in_modal_domain, self.lines(node));
        for (name, value) in spec.changes_from(previous.map(|previous| &previous.spec)) {
            match value {
                Some(value) => element.set_attribute(name, value)?,
                None => element.remove_attribute(name)?,
            }
        }
        let scrolls = semantic.scroll.is_some();
        let scrolled = previous.is_some_and(|previous| previous.node.semantic.scroll.is_some());
        match (scrolled, scrolls) {
            (false, true) => element.set_attribute(SCROLL_ATTRIBUTE, "true")?,
            (true, false) => element.remove_attribute(SCROLL_ATTRIBUTE)?,
            (true, true) | (false, false) => {}
        }
        self.sync_control(element, node, &spec);
        let inline = match is_void_tag(spec.tag) {
            true => Vec::new(),
            false => inline_content(
                node,
                &spec,
                context.origin,
                context.in_modal_domain,
                context.density,
            ),
        };
        let painted = previous.map_or(&[][..], |previous| &previous.inline);
        if painted != inline {
            self.paint_inline(element, painted.len(), &inline)?;
        }
        Ok(Applied {
            node: node.clone(),
            context,
            spec,
            style,
            inline,
        })
    }

    fn lines(&self, node: &A11yNode) -> TextLines {
        let wraps = node
            .semantic
            .value_text
            .as_ref()
            .is_some_and(|value| value.contains('\n'));
        match wraps || self.multiline.contains(&node.semantic.node) {
            true => TextLines::Multiple,
            false => TextLines::Single,
        }
    }

    fn make_multiline(&mut self, id: NodeId) -> Result<Option<HtmlElement>, JsValue> {
        if !self.multiline.insert(id) {
            return Ok(None);
        }
        let Some(previous) = self
            .elements
            .get(&id)
            .filter(|element| element.dyn_ref::<HtmlInputElement>().is_some())
            .cloned()
        else {
            return Ok(None);
        };
        let Some(applied) = self.applied.remove(&id) else {
            return Ok(None);
        };
        let was_active = self.document.active_element().as_ref() == Some(&previous);
        let area = self.document.create_element("textarea")?;
        area.set_attribute(NODE_ATTRIBUTE, &dom_node_key(id))?;
        let painted = self.paint(&area, &applied.node, applied.context, None)?;
        previous.replace_with_with_node_1(&area)?;
        self.elements.insert(id, area.clone());
        self.applied.insert(id, painted);
        Ok(was_active.then(|| area.unchecked_into()))
    }

    fn sync_control(&self, element: &Element, node: &A11yNode, spec: &DomElementSpec) {
        let id = node.semantic.node;
        if let (Some(checked), Some(input)) =
            (spec.input_checked, element.dyn_ref::<HtmlInputElement>())
        {
            input.set_checked(checked);
        }
        let Some(value) = spec.input_value.as_deref() else {
            return;
        };
        if let Some(control) = TextControl::of(element) {
            if self.editing.get() != Some(id) {
                if control.value() != value {
                    control.set_value(value);
                }
                self.cached_text.borrow_mut().insert(id, value.to_owned());
            }
            return;
        }
        if let Some(input) = element.dyn_ref::<HtmlInputElement>()
            && input.value() != value
        {
            input.set_value(value);
        }
        if let Some(range) = node.semantic.numeric_range {
            let clamped = NumericRangeSemantics {
                value: range.value.clamp(range.min, range.max),
                ..range
            };
            self.cached_numeric.borrow_mut().insert(id, clamped);
        }
    }

    fn paint_inline(
        &self,
        element: &Element,
        painted: usize,
        inline: &[InlineContent],
    ) -> Result<(), JsValue> {
        for _ in 0..painted {
            element
                .first_element_child()
                .expect("invariant: painted inline content precedes the mirrored children")
                .remove();
        }
        let anchor = element.first_element_child();
        for content in inline {
            let child = match content {
                InlineContent::Spacer { width, height } => {
                    let spacer = self.document.create_element("div")?;
                    spacer.set_attribute(SPACER_ATTRIBUTE, "")?;
                    spacer.set_attribute("aria-hidden", "true")?;
                    spacer.set_attribute(
                        "style",
                        &format!(
                            "position:absolute;left:0;top:0;width:{width}px;height:{height}px;pointer-events:none;visibility:hidden"
                        ),
                    )?;
                    spacer
                }
                InlineContent::Run { text, area } => {
                    let span = self.document.create_element("span")?;
                    span.set_text_content(Some(text));
                    span.set_attribute("style", &self.run_style(text, *area))?;
                    span
                }
                InlineContent::Link {
                    tag,
                    attributes,
                    area,
                    reachable,
                } => {
                    let link = self.document.create_element(tag)?;
                    if *reachable {
                        link.set_attribute("href", "#")?;
                        link.set_attribute("tabindex", "-1")?;
                    }
                    for (name, value) in attributes {
                        link.set_attribute(name, value)?;
                    }
                    link.set_attribute(
                        "style",
                        &format!(
                            "position:absolute;left:{}px;top:{}px;width:{}px;height:{}px;margin:0;padding:0;border:0;cursor:inherit",
                            area.x, area.y, area.w, area.h,
                        ),
                    )?;
                    link
                }
            };
            element.insert_before(&child, anchor.as_ref().map(AsRef::as_ref))?;
        }
        Ok(())
    }

    fn run_style(&self, text: &str, area: Area) -> String {
        let size = (area.h * 0.8).max(1.0);
        let natural = self
            .measure_cache
            .borrow_mut()
            .width(&self.measure, size, text);
        let scale = if natural > 0.0 { area.w / natural } else { 1.0 };
        let Area { x, y, h, .. } = area;
        format!(
            "position:absolute;left:{x}px;top:{y}px;height:{h}px;font:{size}px sans-serif;line-height:{h}px;white-space:pre;pointer-events:none;transform-origin:0 0;transform:scaleX({scale})"
        )
    }
}

fn element_style(node: &A11yNode, context: Context) -> String {
    let semantic = &node.semantic;
    let interactive = is_interactive_node(semantic) && context.in_modal_domain;
    let pointer_events = if interactive { "auto" } else { "none" };
    let overflow = if semantic.scroll.is_some() {
        "auto"
    } else {
        "visible"
    };
    let transparent_control = if interactive {
        "opacity:0;background:transparent;color:transparent;-webkit-text-fill-color:transparent;appearance:none;-webkit-appearance:none;outline:none;resize:none;font-size:16px;scrollbar-width:none;"
    } else {
        ""
    };
    match node.bounds {
        Some(bounds) => {
            let Area { x, y, w, h } = Area::within(bounds, context.origin);
            format!(
                "position:absolute;left:{x}px;top:{y}px;width:{w}px;height:{h}px;margin:0;padding:0;border:0;box-sizing:border-box;overflow:{overflow};touch-action:none;cursor:inherit;pointer-events:{pointer_events};{transparent_control}"
            )
        }
        None => format!(
            "position:absolute;left:0;top:0;margin:0;padding:0;border:0;touch-action:none;cursor:inherit;pointer-events:{pointer_events};{transparent_control}"
        ),
    }
}

fn spoken(node: &A11yNode) -> String {
    let semantic = &node.semantic;
    if !semantic.label.is_empty() {
        return semantic.label.clone();
    }
    node.text
        .iter()
        .flat_map(|text| text.runs.iter())
        .map(|run| run.content.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn resolve_node(event: &Event) -> Option<(Element, NodeId)> {
    let element = event
        .target()
        .and_then(|target| target.dyn_into::<Element>().ok())
        .and_then(|element| {
            element
                .closest(&format!("[{NODE_ATTRIBUTE}]"))
                .ok()
                .flatten()
        })?;
    let node = element
        .get_attribute(NODE_ATTRIBUTE)
        .and_then(|key| parse_dom_node_key(&key))?;
    Some((element, node))
}

fn focus_without_scroll(element: &HtmlElement, syncing_focus: &Cell<bool>) {
    let options = FocusOptions::new();
    options.set_prevent_scroll(true);
    syncing_focus.set(true);
    if let Err(error) = element.focus_with_options(&options) {
        web_sys::console::warn_1(&error);
    }
    syncing_focus.set(false);
}

fn px(value: f64) -> String {
    format!("{value}px")
}
