use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use aqua_a11y::{
    dom_action_for_click, dom_node_key, parse_dom_node_key, DOM_LINK_ATTRIBUTE,
    DOM_NODE_ATTRIBUTE as NODE_ATTRIBUTE,
};
use aqua_core::{Key, Modifiers, NodeId, NumericRangeSemantics, Rect};
use aqua_graph::Extent;
use aqua_protocol::{
    A11yAction, A11yActionData, A11yActionRequest, A11yNode, AccessTreeUpdate, LogicalSize,
};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{
    AddEventListenerOptions, CanvasRenderingContext2d, Document, Element, Event, FocusOptions,
    HtmlCanvasElement, HtmlElement, HtmlInputElement, InputEvent, MouseEvent,
};

use super::viewport::client_scale;
use crate::runtime::AccessSink;
use crate::web_access_model::{
    classify_click_action, classify_numeric_action, classify_scroll_key,
    classify_text_input_action, compute_modal_domain, is_interactive_node, is_void_tag,
    project_web_node, tag_for_role, LiveAnnouncementTracker,
};

const REFRESH_SECONDS: f64 = 0.25;

const SCROLL_ATTRIBUTE: &str = "data-aqua-scroll";
const SPACER_ATTRIBUTE: &str = "data-aqua-spacer";
const TABBABLE: &str = "[tabindex=\"0\"]";

pub(super) struct DomMirror {
    shared: Rc<RefCell<Mirror>>,
    syncing_focus: Rc<Cell<bool>>,
}

pub(super) struct MirrorHandle {
    shared: Rc<RefCell<Mirror>>,
    syncing_focus: Rc<Cell<bool>>,
    suppress_click: Rc<Cell<bool>>,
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

struct Mirror {
    document: Document,
    host: HtmlElement,
    canvas: HtmlCanvasElement,
    layer: HtmlElement,
    polite_announcer: AnnouncerChannel,
    assertive_announcer: AnnouncerChannel,
    measure: CanvasRenderingContext2d,
    elements: HashMap<NodeId, Element>,
    applied: HashMap<NodeId, (A11yNode, bool, Origin, (f64, f64))>,
    cached_numeric: Rc<RefCell<HashMap<NodeId, NumericRangeSemantics>>>,
    cached_text: Rc<RefCell<HashMap<NodeId, String>>>,
    cached_scroll: Rc<RefCell<HashMap<NodeId, (f64, f64)>>>,
    live_announcer: LiveAnnouncementTracker,
    actions: Rc<RefCell<Vec<A11yActionRequest>>>,
    syncing_scroll: Rc<Cell<bool>>,
    focus: Option<NodeId>,
    has_modal: bool,
    applied_at: f64,
    deferred: bool,
    force_apply: bool,
    pending_update: Option<AccessTreeUpdate>,
    _listeners: Vec<Closure<dyn FnMut(Event)>>,
}

impl DomMirror {
    pub(super) fn install(canvas: &HtmlCanvasElement) -> Result<(Self, MirrorHandle), JsValue> {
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

        let layer: HtmlElement = document.create_element("div")?.unchecked_into();
        layer.set_attribute("data-aqua-mirror", "")?;
        layer.set_attribute(
            "style",
            "position:fixed;left:0;top:0;width:0;height:0;overflow:hidden;pointer-events:none;touch-action:none;user-select:none;-webkit-user-select:none;-webkit-touch-callout:none;-webkit-tap-highlight-color:transparent;color:transparent;-webkit-text-fill-color:transparent;contain:strict;z-index:1",
        )?;

        let polite_announcer = AnnouncerChannel::new(&document, "polite", "status", "polite")?;
        let assertive_announcer =
            AnnouncerChannel::new(&document, "assertive", "alert", "assertive")?;

        host.append_child(&layer)?;
        host.append_child(&polite_announcer.container)?;
        host.append_child(&assertive_announcer.container)?;

        let measure: CanvasRenderingContext2d = document
            .create_element("canvas")?
            .unchecked_into::<HtmlCanvasElement>()
            .get_context("2d")?
            .ok_or_else(|| JsValue::from_str("no 2d context to measure mirrored text"))?
            .unchecked_into();

        let actions = Rc::new(RefCell::new(Vec::new()));
        let cached_numeric: Rc<RefCell<HashMap<NodeId, NumericRangeSemantics>>> =
            Rc::new(RefCell::new(HashMap::new()));
        let cached_text: Rc<RefCell<HashMap<NodeId, String>>> =
            Rc::new(RefCell::new(HashMap::new()));
        let cached_scroll: Rc<RefCell<HashMap<NodeId, (f64, f64)>>> =
            Rc::new(RefCell::new(HashMap::new()));
        let syncing_focus = Rc::new(Cell::new(false));
        let syncing_scroll = Rc::new(Cell::new(false));
        let suppress_click = Rc::new(Cell::new(false));

        let mut listeners: Vec<Closure<dyn FnMut(Event)>> = Vec::with_capacity(6);

        // 1. focusin -> A11yAction::Focus (+ ScrollIntoView when inside a ScrollRegion)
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
                let mut queue = actions.borrow_mut();
                queue.push(A11yActionRequest {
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
                    queue.push(A11yActionRequest {
                        node,
                        action: A11yAction::ScrollIntoView,
                        data: A11yActionData::None,
                    });
                }
            }
        });
        layer.add_event_listener_with_callback("focusin", on_focusin.as_ref().unchecked_ref())?;
        listeners.push(on_focusin);

        // 2. click -> A11yAction::Press / Expand / Collapse (suppressed when pointer/key already handled)
        let on_click = Closure::<dyn FnMut(Event)>::new({
            let actions = Rc::clone(&actions);
            let suppress_click = Rc::clone(&suppress_click);
            move |event: Event| {
                let Some((element, node)) = resolve_node(&event) else {
                    return;
                };
                event.prevent_default();
                if suppress_click.replace(false) {
                    return;
                }
                if let Some(index) = event
                    .target()
                    .and_then(|target| target.dyn_into::<Element>().ok())
                    .and_then(|element| element.get_attribute(DOM_LINK_ATTRIBUTE))
                {
                    if let Some(request) = dom_action_for_click(&dom_node_key(node), Some(&index)) {
                        actions.borrow_mut().push(request);
                    }
                    return;
                }
                let expanded = element.get_attribute("aria-expanded");
                let action = classify_click_action(expanded.as_deref());
                actions.borrow_mut().push(A11yActionRequest {
                    node,
                    action,
                    data: A11yActionData::None,
                });
            }
        });
        layer.add_event_listener_with_callback("click", on_click.as_ref().unchecked_ref())?;
        listeners.push(on_click);

        // 3. input -> SetValue, ReplaceSelectedText, Increment, Decrement
        let on_input = Closure::<dyn FnMut(Event)>::new({
            let actions = Rc::clone(&actions);
            let cached_numeric = Rc::clone(&cached_numeric);
            let cached_text = Rc::clone(&cached_text);
            move |event: Event| {
                let Some((element, node)) = resolve_node(&event) else {
                    return;
                };
                if let Ok(input) = element.clone().dyn_into::<HtmlInputElement>() {
                    let kind = input.type_();
                    if kind == "range" {
                        if let Ok(next) = input.value().parse::<f64>() {
                            let previous = cached_numeric.borrow().get(&node).copied();
                            if let Some((action, data)) = classify_numeric_action(previous, next) {
                                if let Some(entry) = cached_numeric.borrow_mut().get_mut(&node) {
                                    entry.value = next;
                                }
                                actions
                                    .borrow_mut()
                                    .push(A11yActionRequest { node, action, data });
                            }
                        }
                    } else if matches!(kind.as_str(), "text" | "password") {
                        let input_event = event.dyn_ref::<InputEvent>();
                        let input_type = input_event.map(InputEvent::input_type);
                        let data = input_event.and_then(InputEvent::data);
                        let value = input.value();
                        let (action, action_data) = classify_text_input_action(
                            input_type.as_deref(),
                            data.as_deref(),
                            &value,
                        );
                        cached_text.borrow_mut().insert(node, value);
                        actions.borrow_mut().push(A11yActionRequest {
                            node,
                            action,
                            data: action_data,
                        });
                    }
                }
            }
        });
        layer.add_event_listener_with_callback("input", on_input.as_ref().unchecked_ref())?;
        listeners.push(on_input);

        // 4. change -> SetValue, Increment, Decrement (deduplicated against input)
        let on_change = Closure::<dyn FnMut(Event)>::new({
            let actions = Rc::clone(&actions);
            let cached_numeric = Rc::clone(&cached_numeric);
            let cached_text = Rc::clone(&cached_text);
            move |event: Event| {
                let Some((element, node)) = resolve_node(&event) else {
                    return;
                };
                if let Ok(input) = element.clone().dyn_into::<HtmlInputElement>() {
                    let kind = input.type_();
                    if kind == "range" {
                        if let Ok(next) = input.value().parse::<f64>() {
                            let previous = cached_numeric.borrow().get(&node).copied();
                            if let Some((action, data)) = classify_numeric_action(previous, next) {
                                if let Some(entry) = cached_numeric.borrow_mut().get_mut(&node) {
                                    entry.value = next;
                                }
                                actions
                                    .borrow_mut()
                                    .push(A11yActionRequest { node, action, data });
                            }
                        }
                    } else if matches!(kind.as_str(), "text" | "password") {
                        let value = input.value();
                        let unchanged = cached_text
                            .borrow()
                            .get(&node)
                            .is_some_and(|prev| prev == &value);
                        if !unchanged {
                            cached_text.borrow_mut().insert(node, value.clone());
                            actions.borrow_mut().push(A11yActionRequest {
                                node,
                                action: A11yAction::SetValue,
                                data: A11yActionData::Value(value),
                            });
                        }
                    }
                }
            }
        });
        layer.add_event_listener_with_callback("change", on_change.as_ref().unchecked_ref())?;
        listeners.push(on_change);

        // 5. contextmenu -> A11yAction::ShowContextMenu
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
                actions.borrow_mut().push(A11yActionRequest {
                    node,
                    action: A11yAction::ShowContextMenu,
                    data: A11yActionData::None,
                });
            }
        });
        layer.add_event_listener_with_callback(
            "contextmenu",
            on_contextmenu.as_ref().unchecked_ref(),
        )?;
        listeners.push(on_contextmenu);

        // 6. scroll (capture phase because scroll does not bubble) -> SetScrollOffset
        let on_scroll = Closure::<dyn FnMut(Event)>::new({
            let actions = Rc::clone(&actions);
            let cached_scroll = Rc::clone(&cached_scroll);
            let syncing_scroll = Rc::clone(&syncing_scroll);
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
                actions.borrow_mut().push(A11yActionRequest {
                    node,
                    action: A11yAction::SetScrollOffset,
                    data: A11yActionData::ScrollOffset { x, y },
                });
            }
        });
        let capture_options = AddEventListenerOptions::new();
        capture_options.set_capture(true);
        layer.add_event_listener_with_callback_and_add_event_listener_options(
            "scroll",
            on_scroll.as_ref().unchecked_ref(),
            &capture_options,
        )?;
        listeners.push(on_scroll);

        let shared = Rc::new(RefCell::new(Mirror {
            document,
            host,
            canvas: canvas.clone(),
            layer,
            polite_announcer,
            assertive_announcer,
            measure,
            elements: HashMap::new(),
            applied: HashMap::new(),
            cached_numeric,
            cached_text,
            cached_scroll,
            live_announcer: LiveAnnouncementTracker::default(),
            actions,
            syncing_scroll,
            focus: None,
            has_modal: false,
            applied_at: f64::NEG_INFINITY,
            deferred: false,
            force_apply: false,
            pending_update: None,
            _listeners: listeners,
        }));
        Ok((
            Self {
                shared: Rc::clone(&shared),
                syncing_focus: Rc::clone(&syncing_focus),
            },
            MirrorHandle {
                shared,
                syncing_focus,
                suppress_click,
            },
        ))
    }

    fn apply_now(&self, update: &AccessTreeUpdate) {
        let focus_target = {
            let mut mirror = self.shared.borrow_mut();
            let target = match mirror.apply(update) {
                Ok(target) => target,
                Err(error) => {
                    web_sys::console::warn_1(&error);
                    None
                }
            };
            mirror.applied_at = now_seconds();
            mirror.deferred = false;
            mirror.force_apply = false;
            mirror.pending_update = None;
            target
        };
        if let Some(element) = focus_target {
            focus_without_scroll(&element, &self.syncing_focus);
        }
    }
}

impl MirrorHandle {
    pub(super) fn host(&self) -> HtmlElement {
        self.shared.borrow().host.clone()
    }

    pub(super) fn is_syncing_focus(&self) -> bool {
        self.syncing_focus.get()
    }

    pub(super) fn suppress_next_click(&self) {
        self.suppress_click.set(true);
    }

    pub(super) fn clear_click_suppression(&self) {
        self.suppress_click.set(false);
    }

    pub(super) fn wants_refresh(&self) -> bool {
        let mirror = self.shared.borrow();
        mirror.deferred && now_seconds() - mirror.applied_at >= REFRESH_SECONDS
    }

    pub(super) fn flush_deferred(&self) {
        let pending = {
            let mut mirror = self.shared.borrow_mut();
            if mirror.deferred && now_seconds() - mirror.applied_at >= REFRESH_SECONDS {
                mirror.pending_update.take()
            } else {
                None
            }
        };
        if let Some(update) = pending {
            let focus_target = {
                let mut mirror = self.shared.borrow_mut();
                let target = match mirror.apply(&update) {
                    Ok(target) => target,
                    Err(error) => {
                        web_sys::console::warn_1(&error);
                        None
                    }
                };
                mirror.applied_at = now_seconds();
                mirror.deferred = false;
                target
            };
            if let Some(element) = focus_target {
                focus_without_scroll(&element, &self.syncing_focus);
            }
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
        mirror.actions.borrow_mut().push(A11yActionRequest {
            node,
            action: A11yAction::Scroll(direction),
            data: A11yActionData::None,
        });
        true
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        if let Some(parent) = self.host.parent_node() {
            let _ = parent.insert_before(self.canvas.as_ref(), Some(self.host.as_ref()));
        }
        self.layer.remove();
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
        let should_apply_now = {
            let mut mirror = self.shared.borrow_mut();
            let focus_changed = mirror.focus != Some(update.focus);
            let modal_active = update.nodes.iter().any(|node| node.semantic.modal);
            let modal_changed = mirror.has_modal != modal_active;
            let live_changed = update.nodes.iter().any(|node| {
                node.semantic.live.is_some_and(|politeness| {
                    mirror.live_announcer.has_pending_announcement(
                        node.semantic.node,
                        politeness,
                        &spoken(node),
                    )
                })
            });
            let due = now_seconds() - mirror.applied_at >= REFRESH_SECONDS;
            if focus_changed
                || modal_changed
                || live_changed
                || mirror.force_apply
                || due
                || mirror.applied.is_empty()
            {
                true
            } else {
                mirror.deferred = true;
                mirror.pending_update = Some(update.clone());
                false
            }
        };
        if should_apply_now {
            self.apply_now(update);
        }
    }

    fn drain_actions(&mut self) -> Vec<A11yActionRequest> {
        let mut mirror = self.shared.borrow_mut();
        let drained = std::mem::take(&mut *mirror.actions.borrow_mut());
        if !drained.is_empty() {
            mirror.force_apply = true;
        }
        drained
    }
}

impl Mirror {
    fn apply(&mut self, update: &AccessTreeUpdate) -> Result<Option<HtmlElement>, JsValue> {
        let canvas = self.canvas.get_bounding_client_rect();
        let style = self.layer.style();
        style.set_property("left", &px(canvas.left()))?;
        style.set_property("top", &px(canvas.top()))?;
        let pixels = Extent::new(self.canvas.width(), self.canvas.height());
        let display = LogicalSize::new(canvas.width(), canvas.height());
        let (x, y) = client_scale(display, pixels);
        style.set_property("width", &px(f64::from(pixels.width)))?;
        style.set_property("height", &px(f64::from(pixels.height)))?;
        style.set_property("transform-origin", "0 0")?;
        style.set_property("transform", &format!("scale({x}, {y})"))?;

        let scale_x = f64::from(pixels.width.max(1)) / display.width.max(1.0);
        let scale_y = f64::from(pixels.height.max(1)) / display.height.max(1.0);

        let (has_modal, outside_modal) = compute_modal_domain(update);
        self.has_modal = has_modal;
        self.live_announcer.begin_frame();

        let nodes: HashMap<NodeId, &A11yNode> = update
            .nodes
            .iter()
            .map(|node| (node.semantic.node, node))
            .collect();
        let mut live = HashSet::with_capacity(nodes.len());
        let mut stack = vec![(update.root, None::<NodeId>, Origin::default())];
        while let Some((id, parent, origin)) = stack.pop() {
            let Some(node) = nodes.get(&id) else { continue };
            live.insert(id);
            let element = self.element(id, node)?;
            let container: &Element = match parent.and_then(|parent| self.elements.get(&parent)) {
                Some(parent) => parent,
                None => self.layer.as_ref(),
            };
            if element.parent_element().as_ref() != Some(container) {
                container.append_child(&element)?;
            }
            let own = node.bounds.map_or(origin, |bounds| Origin {
                x: bounds.x,
                y: bounds.y,
            });
            let in_modal_domain = !outside_modal.contains(&id);
            let changed =
                self.applied
                    .get(&id)
                    .is_none_or(|(prev, prev_domain, old_origin, scale)| {
                        prev != *node
                            || *prev_domain != in_modal_domain
                            || *old_origin != origin
                            || *scale != (scale_x, scale_y)
                    });
            if changed || is_void_tag(tag_for_role(&node.semantic.role)) {
                self.paint(&element, node, origin, in_modal_domain, (scale_x, scale_y))?;
                self.applied.insert(
                    id,
                    ((*node).clone(), in_modal_domain, origin, (scale_x, scale_y)),
                );
            }
            if let Some(politeness) = node.semantic.live {
                self.live_announcer.observe(id, politeness, spoken(node));
            } else {
                self.live_announcer.remove(id);
            }
            for child in node.children.iter().rev() {
                stack.push((*child, Some(id), own));
            }
        }
        self.order(update.root, &nodes)?;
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
            self.cached_numeric.borrow_mut().remove(&id);
            self.cached_text.borrow_mut().remove(&id);
            self.cached_scroll.borrow_mut().remove(&id);
            self.live_announcer.remove(id);
        }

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
        // If focus is inside our host (e.g. on canvas or a stale element) and doesn't match Aqua's focused node, sync it.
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

    fn order(&self, root: NodeId, nodes: &HashMap<NodeId, &A11yNode>) -> Result<(), JsValue> {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let (Some(node), Some(element)) = (nodes.get(&id), self.elements.get(&id)) else {
                continue;
            };
            let first = prefix_children(node);
            for (index, child) in node.children.iter().enumerate() {
                let Some(child_element) = self.elements.get(child) else {
                    continue;
                };
                let position = (first + index) as u32;
                if element.children().item(position).as_ref() != Some(child_element) {
                    let before = element.children().item(position);
                    element.insert_before(child_element, before.as_ref().map(AsRef::as_ref))?;
                }
                stack.push(*child);
            }
        }
        Ok(())
    }

    fn element(&mut self, id: NodeId, node: &A11yNode) -> Result<Element, JsValue> {
        let tag = tag_for_role(&node.semantic.role);
        if let Some(existing) = self.elements.get(&id)
            && existing.tag_name().eq_ignore_ascii_case(tag)
        {
            return Ok(existing.clone());
        }
        let element = self.document.create_element(tag)?;
        element.set_attribute(NODE_ATTRIBUTE, &dom_node_key(id))?;
        if let Some(previous) = self.elements.insert(id, element.clone()) {
            previous.replace_with_with_node_1(&element)?;
            self.applied.remove(&id);
        }
        Ok(element)
    }

    fn paint(
        &self,
        element: &Element,
        node: &A11yNode,
        origin: Origin,
        in_modal_domain: bool,
        scale: (f64, f64),
    ) -> Result<(), JsValue> {
        let semantic = &node.semantic;
        let tag = tag_for_role(&semantic.role);
        let interactive = is_interactive_node(semantic) && in_modal_domain;
        let pointer_events = if interactive { "auto" } else { "none" };
        let overflow = if semantic.scroll.is_some() {
            "auto"
        } else {
            "visible"
        };
        let transparent_control = if interactive {
            "opacity:0;background:transparent;color:transparent;-webkit-text-fill-color:transparent;appearance:none;-webkit-appearance:none;outline:none;scrollbar-width:none;"
        } else {
            ""
        };
        let style = match node.bounds {
            Some(bounds) => format!(
                "position:absolute;left:{}px;top:{}px;width:{}px;height:{}px;margin:0;padding:0;border:0;box-sizing:border-box;overflow:{overflow};cursor:inherit;pointer-events:{pointer_events};{transparent_control}",
                bounds.x - origin.x,
                bounds.y - origin.y,
                bounds.w.max(0.0),
                bounds.h.max(0.0),
            ),
            None => format!(
                "position:absolute;left:0;top:0;margin:0;padding:0;border:0;cursor:inherit;pointer-events:{pointer_events};{transparent_control}"
            ),
        };
        element.set_attribute("style", &style)?;

        let spec = project_web_node(node, in_modal_domain);
        for (name, value) in spec.attribute_updates() {
            match value {
                Some(value) => element.set_attribute(name, value)?,
                None => element.remove_attribute(name)?,
            }
        }

        if semantic.scroll.is_some() {
            element.set_attribute(SCROLL_ATTRIBUTE, "true")?;
        } else {
            element.remove_attribute(SCROLL_ATTRIBUTE)?;
        }

        // Sync native form control properties & action deduplication caches.
        if let Ok(input) = element.clone().dyn_into::<HtmlInputElement>() {
            if let Some(checked) = spec.input_checked {
                input.set_checked(checked);
            }
            if let Some(value) = spec.input_value.as_deref() {
                if input.value() != value {
                    input.set_value(value);
                }
                match spec.attribute("type") {
                    Some("range") => {
                        if let Some(range) = semantic.numeric_range {
                            let clamped = NumericRangeSemantics {
                                value: range.value.clamp(range.min, range.max),
                                ..range
                            };
                            self.cached_numeric
                                .borrow_mut()
                                .insert(semantic.node, clamped);
                        }
                    }
                    Some("text" | "password") => {
                        self.cached_text
                            .borrow_mut()
                            .insert(semantic.node, value.to_owned());
                    }
                    _ => {}
                }
            }
        }
        if is_void_tag(tag) {
            return Ok(());
        }

        while element.children().length() > 0 {
            let Some(first) = element.first_element_child() else {
                break;
            };
            if first.has_attribute(NODE_ATTRIBUTE) {
                break;
            }
            first.remove();
        }

        let anchor = element.first_element_child();

        // Insert a transparent spacer for scrollable regions so native scrollTop/scrollLeft don't clamp to 0.
        if let Some(scroll) = semantic.scroll {
            let bounds = node.bounds.unwrap_or(Rect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            });
            let total_w = f64::from(bounds.w.max(0.0)) + scroll.x_max.max(0.0) * scale.0;
            let total_h = f64::from(bounds.h.max(0.0)) + scroll.y_max.max(0.0) * scale.1;
            let spacer = self.document.create_element("div")?;
            spacer.set_attribute(SPACER_ATTRIBUTE, "")?;
            spacer.set_attribute("aria-hidden", "true")?;
            spacer.set_attribute(
                "style",
                &format!(
                    "position:absolute;left:0;top:0;width:{total_w}px;height:{total_h}px;pointer-events:none;visibility:hidden"
                ),
            )?;
            element.insert_before(&spacer, anchor.as_ref().map(AsRef::as_ref))?;
            let sx = f64::from(node.scroll.x);
            let sy = f64::from(node.scroll.y);
            self.cached_scroll
                .borrow_mut()
                .insert(semantic.node, (sx, sy));
            self.syncing_scroll.set(true);
            element.set_scroll_left(sx.round() as i32);
            element.set_scroll_top(sy.round() as i32);
            self.syncing_scroll.set(false);
        }

        let runs = runs_of(node);
        if runs == 0 && spec.links.is_empty() {
            return Ok(());
        }
        let own = node.bounds.unwrap_or(Rect {
            x: origin.x,
            y: origin.y,
            w: 0.0,
            h: 0.0,
        });
        for run in node.text.iter().flat_map(|text| text.runs.iter()) {
            let span = self.document.create_element("span")?;
            span.set_text_content(Some(&run.text));
            span.set_attribute("style", &self.run_style(&run.text, run.bounds, own))?;
            element.insert_before(&span, anchor.as_ref().map(AsRef::as_ref))?;
        }
        for link in &spec.links {
            let anchor_element = self.document.create_element(link.tag)?;
            if in_modal_domain && !semantic.disabled {
                anchor_element.set_attribute("href", "#")?;
                anchor_element.set_attribute("tabindex", "-1")?;
            }
            for (name, value) in &link.attributes {
                anchor_element.set_attribute(name, value)?;
            }
            anchor_element.set_attribute(
                "style",
                &format!(
                    "position:absolute;left:{}px;top:{}px;width:{}px;height:{}px;margin:0;padding:0;border:0;cursor:inherit",
                    link.bounds.x - own.x,
                    link.bounds.y - own.y,
                    link.bounds.w.max(0.0),
                    link.bounds.h.max(0.0),
                ),
            )?;
            element.insert_before(&anchor_element, anchor.as_ref().map(AsRef::as_ref))?;
        }
        Ok(())
    }

    fn run_style(&self, text: &str, bounds: Rect, own: Rect) -> String {
        let size = (bounds.h * 0.8).max(1.0);
        self.measure.set_font(&format!("{size}px sans-serif"));
        let natural = self
            .measure
            .measure_text(text)
            .map_or(0.0, |metrics| metrics.width() as f32);
        let scale = if natural > 0.0 {
            bounds.w / natural
        } else {
            1.0
        };
        format!(
            "position:absolute;left:{}px;top:{}px;height:{}px;line-height:{}px;font:{size}px sans-serif;white-space:pre;pointer-events:none;transform-origin:0 0;transform:scaleX({scale})",
            bounds.x - own.x,
            bounds.y - own.y,
            bounds.h,
            bounds.h,
        )
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Origin {
    x: f32,
    y: f32,
}

fn runs_of(node: &A11yNode) -> usize {
    let tag = tag_for_role(&node.semantic.role);
    if is_void_tag(tag) {
        return 0;
    }
    node.text.as_ref().map_or(0, |text| text.runs.len())
}

fn prefix_children(node: &A11yNode) -> usize {
    let tag = tag_for_role(&node.semantic.role);
    if is_void_tag(tag) {
        return 0;
    }
    let spacer = usize::from(node.semantic.scroll.is_some());
    spacer + runs_of(node) + node.text.as_ref().map_or(0, |text| text.links.len())
}

fn spoken(node: &A11yNode) -> String {
    let semantic = &node.semantic;
    if !semantic.label.is_empty() {
        return semantic.label.clone();
    }
    node.text
        .iter()
        .flat_map(|text| text.runs.iter())
        .map(|run| run.text.as_str())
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

fn now_seconds() -> f64 {
    web_sys::window()
        .and_then(|browser| browser.performance())
        .map_or(0.0, |performance| performance.now() / 1000.0)
}
