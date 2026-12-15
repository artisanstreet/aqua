use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use aqua_core::{NodeId, Rect, Role, SemanticNode};
use aqua_graph::Extent;
use aqua_protocol::{
    A11yAction, A11yActionData, A11yActionRequest, A11yNode, AccessTreeUpdate, LogicalSize,
};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{CanvasRenderingContext2d, Document, Element, Event, HtmlCanvasElement, HtmlElement};

use super::viewport::client_scale;
use crate::runtime::AccessSink;

const REFRESH_SECONDS: f64 = 0.25;
const NODE_ATTRIBUTE: &str = "data-aqua-node";

pub(super) struct DomMirror {
    shared: Rc<RefCell<Mirror>>,
}

pub(super) struct MirrorHandle {
    shared: Rc<RefCell<Mirror>>,
}

struct Mirror {
    document: Document,
    canvas: HtmlCanvasElement,
    layer: HtmlElement,
    announcer: HtmlElement,
    measure: CanvasRenderingContext2d,
    elements: HashMap<NodeId, Element>,
    applied: HashMap<NodeId, A11yNode>,
    actions: Rc<RefCell<Vec<A11yActionRequest>>>,
    focus: Option<NodeId>,
    applied_at: f64,
    deferred: bool,
    _activate: Closure<dyn FnMut(Event)>,
}

impl DomMirror {
    pub(super) fn install(canvas: &HtmlCanvasElement) -> Result<(Self, MirrorHandle), JsValue> {
        let document = canvas
            .owner_document()
            .ok_or_else(|| JsValue::from_str("the canvas has no document"))?;
        let parent = canvas
            .parent_element()
            .ok_or_else(|| JsValue::from_str("the canvas has no parent"))?;
        let layer: HtmlElement = document.create_element("div")?.unchecked_into();
        layer.set_attribute("data-aqua-mirror", "")?;
        layer.set_attribute(
            "style",
            "position:fixed;left:0;top:0;width:0;height:0;overflow:hidden;pointer-events:none;color:transparent;-webkit-text-fill-color:transparent;contain:strict;z-index:1",
        )?;
        let announcer: HtmlElement = document.create_element("div")?.unchecked_into();
        announcer.set_attribute("aria-live", "polite")?;
        announcer.set_attribute(
            "style",
            "position:fixed;width:1px;height:1px;overflow:hidden;clip-path:inset(50%);white-space:nowrap",
        )?;
        parent.append_child(&layer)?;
        parent.append_child(&announcer)?;
        let measure: CanvasRenderingContext2d = document
            .create_element("canvas")?
            .unchecked_into::<HtmlCanvasElement>()
            .get_context("2d")?
            .ok_or_else(|| JsValue::from_str("no 2d context to measure mirrored text"))?
            .unchecked_into();
        let actions = Rc::new(RefCell::new(Vec::new()));
        let activate = Closure::<dyn FnMut(Event)>::new({
            let actions = Rc::clone(&actions);
            move |event: Event| {
                let node = event
                    .target()
                    .and_then(|target| target.dyn_into::<Element>().ok())
                    .and_then(|element| {
                        element
                            .closest(&format!("[{NODE_ATTRIBUTE}]"))
                            .ok()
                            .flatten()
                    })
                    .and_then(|element| element.get_attribute(NODE_ATTRIBUTE))
                    .and_then(|key| parse_node(&key));
                if let Some(node) = node {
                    event.prevent_default();
                    actions.borrow_mut().push(A11yActionRequest {
                        node,
                        action: A11yAction::Press,
                        data: A11yActionData::None,
                    });
                }
            }
        });
        layer.add_event_listener_with_callback("click", activate.as_ref().unchecked_ref())?;
        let shared = Rc::new(RefCell::new(Mirror {
            document,
            canvas: canvas.clone(),
            layer,
            announcer,
            measure,
            elements: HashMap::new(),
            applied: HashMap::new(),
            actions,
            focus: None,
            applied_at: f64::NEG_INFINITY,
            deferred: false,
            _activate: activate,
        }));
        Ok((
            Self {
                shared: Rc::clone(&shared),
            },
            MirrorHandle { shared },
        ))
    }
}

impl MirrorHandle {
    pub(super) fn wants_refresh(&self) -> bool {
        let mirror = self.shared.borrow();
        mirror.deferred && now_seconds() - mirror.applied_at >= REFRESH_SECONDS
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        self.layer.remove();
        self.announcer.remove();
    }
}

impl AccessSink for DomMirror {
    fn needs_snapshot(&self) -> bool {
        let mut mirror = self.shared.borrow_mut();
        let due = now_seconds() - mirror.applied_at >= REFRESH_SECONDS;
        mirror.deferred = !due;
        due
    }

    fn apply(&mut self, update: &AccessTreeUpdate) {
        let mut mirror = self.shared.borrow_mut();
        if let Err(error) = mirror.apply(update) {
            web_sys::console::warn_1(&error);
        }
        mirror.applied_at = now_seconds();
        mirror.deferred = false;
    }

    fn drain_actions(&mut self) -> Vec<A11yActionRequest> {
        std::mem::take(&mut *self.shared.borrow().actions.borrow_mut())
    }
}

impl Mirror {
    fn apply(&mut self, update: &AccessTreeUpdate) -> Result<(), JsValue> {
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
            if self.applied.get(&id) != Some(*node) {
                self.paint(&element, node, origin)?;
                self.applied.insert(id, (*node).clone());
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
        }
        self.announce(update.focus, &nodes);
        Ok(())
    }

    fn order(&self, root: NodeId, nodes: &HashMap<NodeId, &A11yNode>) -> Result<(), JsValue> {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let (Some(node), Some(element)) = (nodes.get(&id), self.elements.get(&id)) else {
                continue;
            };
            let first = runs_of(node);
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
        let tag = tag(&node.semantic.role);
        if let Some(existing) = self.elements.get(&id)
            && existing.tag_name().eq_ignore_ascii_case(tag)
        {
            return Ok(existing.clone());
        }
        let element = self.document.create_element(tag)?;
        element.set_attribute(NODE_ATTRIBUTE, &node_key(id))?;
        element.set_attribute("id", &node_dom_id(id))?;
        if let Some(previous) = self.elements.insert(id, element.clone()) {
            previous.replace_with_with_node_1(&element)?;
            self.applied.remove(&id);
        }
        Ok(element)
    }

    fn paint(&self, element: &Element, node: &A11yNode, origin: Origin) -> Result<(), JsValue> {
        let semantic = &node.semantic;
        let style = match node.bounds {
            Some(bounds) => format!(
                "position:absolute;left:{}px;top:{}px;width:{}px;height:{}px;margin:0;padding:0;border:0;overflow:{}",
                bounds.x - origin.x,
                bounds.y - origin.y,
                bounds.w.max(0.0),
                bounds.h.max(0.0),
                if semantic.scroll.is_some() { "hidden" } else { "visible" },
            ),
            None => "position:absolute;left:0;top:0;margin:0;padding:0;border:0".to_owned(),
        };
        element.set_attribute("style", &style)?;
        for (name, value) in attributes(semantic) {
            match value {
                Some(value) => element.set_attribute(name, &value)?,
                None => element.remove_attribute(name)?,
            }
        }
        let runs = runs_of(node);
        while element.children().length() > 0 {
            let Some(first) = element.first_element_child() else {
                break;
            };
            if first.has_attribute(NODE_ATTRIBUTE) {
                break;
            }
            first.remove();
        }
        if runs == 0 {
            return Ok(());
        }
        let anchor = element.first_element_child();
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
            "position:absolute;left:{}px;top:{}px;height:{}px;line-height:{}px;font:{size}px sans-serif;white-space:pre;transform-origin:0 0;transform:scaleX({scale})",
            bounds.x - own.x,
            bounds.y - own.y,
            bounds.h,
            bounds.h,
        )
    }

    fn announce(&mut self, focus: NodeId, nodes: &HashMap<NodeId, &A11yNode>) {
        if self.focus == Some(focus) {
            return;
        }
        self.focus = Some(focus);
        let Some(node) = nodes.get(&focus) else {
            return;
        };
        let label = spoken(node);
        if !label.is_empty() {
            self.announcer.set_text_content(Some(&label));
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Origin {
    x: f32,
    y: f32,
}

fn runs_of(node: &A11yNode) -> usize {
    node.text.as_ref().map_or(0, |text| text.runs.len())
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

const fn tag(role: &Role) -> &'static str {
    match role {
        Role::Heading(1) => "h1",
        Role::Heading(2) => "h2",
        Role::Heading(3) => "h3",
        Role::Heading(4) => "h4",
        Role::Heading(5) => "h5",
        Role::Heading(_) => "h6",
        Role::Text => "span",
        Role::Image => "div",
        Role::Link => "a",
        Role::List => "ul",
        Role::ListItem => "li",
        Role::Option
        | Role::PasswordField
        | Role::ComboBox
        | Role::Separator
        | Role::Tooltip
        | Role::Group
        | Role::Button
        | Role::Checkbox
        | Role::Switch
        | Role::RadioButton
        | Role::TextField
        | Role::ListBox
        | Role::RadioGroup
        | Role::Tree
        | Role::TreeItem
        | Role::Table
        | Role::Row
        | Role::ColumnHeader
        | Role::Cell
        | Role::Slider
        | Role::ProgressIndicator
        | Role::TabList
        | Role::Tab
        | Role::ScrollRegion
        | Role::Dialog
        | Role::Menu
        | Role::MenuItem => "div",
    }
}

const fn aria_role(role: &Role) -> Option<&'static str> {
    match role {
        Role::Text | Role::Heading(_) | Role::List | Role::ListItem => None,
        Role::Link => Some("link"),
        Role::PasswordField | Role::TextField => Some("textbox"),
        Role::ComboBox => Some("combobox"),
        Role::Option => Some("option"),
        Role::Separator => Some("separator"),
        Role::Tooltip => Some("tooltip"),
        Role::Group | Role::ScrollRegion => Some("group"),
        Role::Button => Some("button"),
        Role::Checkbox => Some("checkbox"),
        Role::Switch => Some("switch"),
        Role::RadioButton => Some("radio"),
        Role::ListBox => Some("listbox"),
        Role::RadioGroup => Some("radiogroup"),
        Role::Tree => Some("tree"),
        Role::TreeItem => Some("treeitem"),
        Role::Table => Some("table"),
        Role::Row => Some("row"),
        Role::ColumnHeader => Some("columnheader"),
        Role::Cell => Some("cell"),
        Role::Slider => Some("slider"),
        Role::ProgressIndicator => Some("progressbar"),
        Role::TabList => Some("tablist"),
        Role::Tab => Some("tab"),
        Role::Image => Some("img"),
        Role::Dialog => Some("dialog"),
        Role::Menu => Some("menu"),
        Role::MenuItem => Some("menuitem"),
    }
}

fn attributes(semantic: &SemanticNode) -> [(&'static str, Option<String>); 12] {
    let flag = |on: bool| on.then(|| "true".to_owned());
    let labelled =
        !matches!(semantic.role, Role::Text | Role::Heading(_)) && !semantic.label.is_empty();
    [
        ("role", aria_role(&semantic.role).map(str::to_owned)),
        ("aria-label", labelled.then(|| semantic.label.clone())),
        ("aria-description", semantic.description.clone()),
        ("aria-disabled", flag(semantic.disabled)),
        (
            "aria-selected",
            matches!(
                semantic.role,
                Role::Option | Role::Tab | Role::TreeItem | Role::Row | Role::Cell
            )
            .then(|| semantic.selected.to_string()),
        ),
        (
            "aria-checked",
            semantic.checked.map(|checked| checked.to_string()),
        ),
        (
            "aria-expanded",
            semantic.expanded.map(|expanded| expanded.to_string()),
        ),
        (
            "aria-activedescendant",
            semantic.active_descendant.map(node_dom_id),
        ),
        ("aria-valuetext", semantic.value_text.clone()),
        ("aria-modal", flag(semantic.modal)),
        ("aria-busy", flag(semantic.busy)),
        ("lang", semantic.language.clone()),
    ]
}

fn px(value: f64) -> String {
    format!("{value}px")
}

fn node_key(id: NodeId) -> String {
    let raw = id.raw();
    format!("{}.{}", raw.index, raw.generation)
}

fn node_dom_id(id: NodeId) -> String {
    let raw = id.raw();
    format!("aqua-node-{}-{}", raw.index, raw.generation)
}

fn parse_node(key: &str) -> Option<NodeId> {
    let (index, generation) = key.split_once('.')?;
    Some(NodeId::from_raw(aqua_core::RawId {
        index: index.parse().ok()?,
        generation: generation.parse().ok()?,
    }))
}

fn now_seconds() -> f64 {
    web_sys::window()
        .and_then(|browser| browser.performance())
        .map_or(0.0, |performance| performance.now() / 1000.0)
}

#[cfg(test)]
mod tests {
    use aqua_core::{NodeId, RawId, Role, SemanticNode};

    use super::{attributes, node_dom_id};

    fn id(index: u32, generation: u32) -> NodeId {
        NodeId::from_raw(RawId { index, generation })
    }

    fn attr(semantic: &SemanticNode, name: &str) -> Option<String> {
        attributes(semantic)
            .into_iter()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value)
    }

    #[test]
    fn attributes_emit_checked_selected_expanded_and_active_descendant() {
        let mut checkbox = SemanticNode::new(id(1, 1), Role::Checkbox);
        checkbox.label = "Remember".into();
        checkbox.checked = Some(true);
        assert_eq!(attr(&checkbox, "role").as_deref(), Some("checkbox"));
        assert_eq!(attr(&checkbox, "aria-checked").as_deref(), Some("true"));

        checkbox.checked = Some(false);
        assert_eq!(attr(&checkbox, "aria-checked").as_deref(), Some("false"));

        let option_id = id(4, 2);
        let mut option = SemanticNode::new(option_id, Role::Option);
        option.label = "Alpha".into();
        option.selected = true;
        assert_eq!(attr(&option, "role").as_deref(), Some("option"));
        assert_eq!(attr(&option, "aria-selected").as_deref(), Some("true"));

        let mut combo = SemanticNode::new(id(2, 1), Role::ComboBox);
        combo.label = "Alpha".into();
        combo.expanded = Some(true);
        combo.active_descendant = Some(option_id);
        assert_eq!(attr(&combo, "role").as_deref(), Some("combobox"));
        assert_eq!(attr(&combo, "aria-expanded").as_deref(), Some("true"));
        assert_eq!(
            attr(&combo, "aria-activedescendant").as_deref(),
            Some(node_dom_id(option_id).as_str())
        );
    }
}
