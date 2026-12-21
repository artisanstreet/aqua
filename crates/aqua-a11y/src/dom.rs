use aqua_core::{LiveRegion, NodeId, RawId, Rect, Role};
use aqua_protocol::{A11yAction, A11yActionData, A11yActionRequest, A11yNode};

pub const DOM_NODE_ATTRIBUTE: &str = "data-aqua-node";
pub const DOM_LINK_ATTRIBUTE: &str = "data-aqua-link";

pub const MANAGED_ATTRIBUTES: &[&str] = &[
    "id",
    "type",
    "readonly",
    "href",
    "tabindex",
    "role",
    "min",
    "max",
    "step",
    "aria-hidden",
    "aria-label",
    "aria-description",
    "aria-disabled",
    "aria-selected",
    "aria-checked",
    "aria-expanded",
    "aria-valuetext",
    "aria-valuemin",
    "aria-valuemax",
    "aria-valuenow",
    "aria-level",
    "aria-rowcount",
    "aria-colcount",
    "aria-rowindex",
    "aria-colindex",
    "aria-posinset",
    "aria-setsize",
    "aria-live",
    "aria-activedescendant",
    "aria-describedby",
    "aria-modal",
    "aria-busy",
    "lang",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DomProjectionOptions {
    pub native_controls: bool,
    pub in_modal_domain: bool,
    pub emit_aria_live: bool,
    pub multiline_text: bool,
}

impl Default for DomProjectionOptions {
    fn default() -> Self {
        Self {
            native_controls: false,
            in_modal_domain: true,
            emit_aria_live: true,
            multiline_text: false,
        }
    }
}

impl DomProjectionOptions {
    #[must_use]
    pub const fn web_mirror(in_modal_domain: bool) -> Self {
        Self {
            native_controls: true,
            in_modal_domain,
            emit_aria_live: false,
            multiline_text: false,
        }
    }

    #[must_use]
    pub const fn with_multiline_text(self, multiline_text: bool) -> Self {
        Self {
            multiline_text,
            ..self
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DomElementSpec {
    pub id: String,
    pub tag: &'static str,
    pub attributes: Vec<(&'static str, String)>,
    pub input_checked: Option<bool>,
    pub input_value: Option<String>,
    pub links: Vec<DomLinkSpec>,
}

impl DomElementSpec {
    #[must_use]
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find_map(|(key, value)| (*key == name).then_some(value.as_str()))
    }

    pub fn attribute_updates(&self) -> impl Iterator<Item = (&'static str, Option<&str>)> {
        MANAGED_ATTRIBUTES
            .iter()
            .copied()
            .map(|name| (name, self.attribute(name)))
    }

    pub fn changes_from<'a>(
        &'a self,
        previous: Option<&'a Self>,
    ) -> impl Iterator<Item = (&'static str, Option<&'a str>)> {
        self.attribute_updates().filter(move |(name, value)| {
            previous.and_then(|previous| previous.attribute(name)) != *value
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DomLinkSpec {
    pub index: usize,
    pub tag: &'static str,
    pub label: String,
    pub bounds: Rect,
    pub focused: bool,
    pub attributes: Vec<(&'static str, String)>,
}

impl DomLinkSpec {
    #[must_use]
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find_map(|(key, value)| (*key == name).then_some(value.as_str()))
    }
}

#[must_use]
pub fn dom_node_id(id: NodeId) -> String {
    let raw = id.raw();
    format!("aqua-node-{}-{}", raw.index, raw.generation)
}

#[must_use]
pub fn dom_node_key(id: NodeId) -> String {
    let raw = id.raw();
    format!("{}.{}", raw.index, raw.generation)
}

#[must_use]
pub fn parse_dom_node_key(key: &str) -> Option<NodeId> {
    let (index, generation) = key.split_once('.')?;
    Some(NodeId::from_raw(RawId {
        index: index.parse().ok()?,
        generation: generation.parse().ok()?,
    }))
}

#[must_use]
pub const fn dom_tag(role: &Role) -> &'static str {
    dom_tag_with_options(
        role,
        DomProjectionOptions {
            native_controls: false,
            in_modal_domain: true,
            emit_aria_live: true,
            multiline_text: false,
        },
    )
}

#[must_use]
pub const fn dom_tag_with_options(role: &Role, options: DomProjectionOptions) -> &'static str {
    if options.native_controls {
        match role {
            Role::Heading(1) => "h1",
            Role::Heading(2) => "h2",
            Role::Heading(3) => "h3",
            Role::Heading(4) => "h4",
            Role::Heading(5) => "h5",
            Role::Heading(_) => "h6",
            Role::Text => "span",
            Role::Link => "a",
            Role::List => "ul",
            Role::ListItem => "li",
            Role::Button | Role::Switch | Role::ComboBox => "button",
            Role::TextField if options.multiline_text => "textarea",
            Role::Checkbox
            | Role::RadioButton
            | Role::TextField
            | Role::TextArea
            | Role::PasswordField
            | Role::Slider => "input",
            Role::Image
            | Role::Option
            | Role::Separator
            | Role::Tooltip
            | Role::Group
            | Role::ListBox
            | Role::RadioGroup
            | Role::Tree
            | Role::TreeItem
            | Role::Table
            | Role::Row
            | Role::ColumnHeader
            | Role::Cell
            | Role::ProgressIndicator
            | Role::TabList
            | Role::Tab
            | Role::ScrollRegion
            | Role::Dialog
            | Role::Menu
            | Role::MenuItem => "div",
        }
    } else {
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
            Role::PasswordField => "input",
            Role::Option
            | Role::ComboBox
            | Role::Separator
            | Role::Tooltip
            | Role::Group
            | Role::Button
            | Role::Checkbox
            | Role::Switch
            | Role::RadioButton
            | Role::TextField
            | Role::TextArea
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
}

const fn native_input_type(role: &Role) -> Option<&'static str> {
    match role {
        Role::Checkbox => Some("checkbox"),
        Role::RadioButton => Some("radio"),
        Role::TextField | Role::TextArea => Some("text"),
        Role::PasswordField => Some("password"),
        Role::Slider => Some("range"),
        _ => None,
    }
}

fn is_void_control(tag: &str) -> bool {
    matches!(tag, "input" | "textarea")
}

fn is_natively_focusable_tag(tag: &str) -> bool {
    matches!(tag, "button" | "input" | "textarea" | "a")
}

#[must_use]
pub fn dom_inline_child_count(node: &A11yNode) -> usize {
    if dom_tag(&node.semantic.role) == "input" {
        return 0;
    }
    node.text
        .as_ref()
        .map_or(0, |text| text.runs.len() + text.links.len())
}

#[must_use]
pub fn dom_action_for_click(node_key: &str, link_index: Option<&str>) -> Option<A11yActionRequest> {
    let node = parse_dom_node_key(node_key)?;
    let data = match link_index {
        Some(raw) => {
            let index = raw.parse::<usize>().ok()?;
            A11yActionData::Custom(i32::try_from(index).ok()?)
        }
        None => A11yActionData::None,
    };
    Some(A11yActionRequest {
        node,
        action: A11yAction::Press,
        data,
    })
}

const fn aria_role(
    role: &Role,
    decorative_image: bool,
    native_controls: bool,
    disabled: bool,
) -> Option<&'static str> {
    if native_controls {
        match role {
            Role::Text
            | Role::Heading(_)
            | Role::List
            | Role::ListItem
            | Role::Button
            | Role::Checkbox
            | Role::RadioButton
            | Role::TextField
            | Role::TextArea
            | Role::PasswordField
            | Role::Slider => None,
            Role::Link => {
                if disabled {
                    Some("link")
                } else {
                    None
                }
            }
            Role::Image if decorative_image => None,
            Role::Image => Some("img"),
            Role::ComboBox => Some("combobox"),
            Role::Switch => Some("switch"),
            Role::Option => Some("option"),
            Role::Separator => Some("separator"),
            Role::Tooltip => Some("tooltip"),
            Role::Group | Role::ScrollRegion => Some("group"),
            Role::ListBox => Some("listbox"),
            Role::RadioGroup => Some("radiogroup"),
            Role::Tree => Some("tree"),
            Role::TreeItem => Some("treeitem"),
            Role::Table => Some("table"),
            Role::Row => Some("row"),
            Role::ColumnHeader => Some("columnheader"),
            Role::Cell => Some("cell"),
            Role::ProgressIndicator => Some("progressbar"),
            Role::TabList => Some("tablist"),
            Role::Tab => Some("tab"),
            Role::Dialog => Some("dialog"),
            Role::Menu => Some("menu"),
            Role::MenuItem => Some("menuitem"),
        }
    } else {
        match role {
            Role::Text | Role::Heading(_) | Role::List | Role::ListItem | Role::PasswordField => {
                None
            }
            Role::Image if decorative_image => None,
            Role::Image => Some("img"),
            Role::Link => Some("link"),
            Role::TextField | Role::TextArea => Some("textbox"),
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
            Role::Dialog => Some("dialog"),
            Role::Menu => Some("menu"),
            Role::MenuItem => Some("menuitem"),
        }
    }
}

fn format_number(value: f64) -> String {
    let normalized = if value == 0.0 { 0.0 } else { value };
    normalized.to_string()
}

#[must_use]
pub fn project_dom_node(node: &A11yNode) -> DomElementSpec {
    project_dom_node_with_options(node, DomProjectionOptions::default())
}

#[must_use]
pub fn project_dom_node_with_options(
    node: &A11yNode,
    options: DomProjectionOptions,
) -> DomElementSpec {
    let semantic = &node.semantic;
    let id = dom_node_id(semantic.node);
    let tag = dom_tag_with_options(&semantic.role, options);
    let has_runs = node.text.as_ref().is_some_and(|text| !text.runs.is_empty());
    let decorative_image = semantic.role == Role::Image && semantic.label.is_empty() && !has_runs;

    let mut attributes = Vec::with_capacity(16);
    attributes.push(("id", id.clone()));

    if options.native_controls {
        if let Some(input_type) = native_input_type(&semantic.role).filter(|_| tag == "input") {
            attributes.push(("type", input_type.to_owned()));
        } else if tag == "button" {
            attributes.push(("type", "button".to_owned()));
        }
        if semantic.role == Role::Link && !semantic.disabled {
            attributes.push(("href", "#".to_owned()));
        }
        if semantic.focusable && !semantic.disabled && options.in_modal_domain {
            attributes.push(("tabindex", "0".to_owned()));
        } else if is_natively_focusable_tag(tag) {
            attributes.push(("tabindex", "-1".to_owned()));
        }
    } else if semantic.role == Role::PasswordField {
        attributes.push(("type", "password".to_owned()));
        attributes.push(("readonly", String::new()));
        attributes.push(("tabindex", "-1".to_owned()));
    }

    if let Some(role) = aria_role(
        &semantic.role,
        decorative_image,
        options.native_controls,
        semantic.disabled,
    ) {
        attributes.push(("role", role.to_owned()));
    }
    if decorative_image {
        attributes.push(("aria-hidden", "true".to_owned()));
    }

    let labelled = match semantic.role {
        Role::Text => false,
        Role::Heading(_) => !semantic.label.is_empty() && !has_runs,
        _ => !semantic.label.is_empty(),
    };
    if labelled {
        attributes.push(("aria-label", semantic.label.clone()));
    }
    if let Some(description) = &semantic.description {
        attributes.push(("aria-description", description.clone()));
    }
    if semantic.disabled {
        attributes.push(("aria-disabled", "true".to_owned()));
    }
    if matches!(
        semantic.role,
        Role::Option | Role::Tab | Role::TreeItem | Role::Row | Role::Cell
    ) {
        attributes.push(("aria-selected", semantic.selected.to_string()));
    }
    let checked = semantic.checked.or_else(|| {
        matches!(semantic.role, Role::Switch | Role::RadioButton).then_some(semantic.selected)
    });
    if let Some(checked) = checked {
        attributes.push(("aria-checked", checked.to_string()));
    }
    if let Some(expanded) = semantic.expanded {
        attributes.push(("aria-expanded", expanded.to_string()));
    }
    if let Some(value_text) = &semantic.value_text {
        attributes.push(("aria-valuetext", value_text.clone()));
    }
    let valid_range = semantic.numeric_range.filter(|range| {
        range.min.is_finite()
            && range.max.is_finite()
            && range.min <= range.max
            && range.value.is_finite()
            && range.step.is_finite()
            && range.step > 0.0
    });
    let clamped_value =
        valid_range.map(|range| format_number(range.value.clamp(range.min, range.max)));
    if let Some(range) = valid_range {
        let min = format_number(range.min);
        let max = format_number(range.max);
        attributes.push(("aria-valuemin", min.clone()));
        attributes.push(("aria-valuemax", max.clone()));
        if let Some(value) = &clamped_value {
            attributes.push(("aria-valuenow", value.clone()));
        }
        if options.native_controls && semantic.role == Role::Slider {
            attributes.push(("min", min));
            attributes.push(("max", max));
            attributes.push(("step", format_number(range.step)));
        }
    }
    if let Some(level) = semantic.level {
        attributes.push(("aria-level", level.to_string()));
    }
    if let Some(collection) = semantic.collection {
        if let Some(count) = collection.row_count {
            attributes.push(("aria-rowcount", count.to_string()));
        }
        if let Some(count) = collection.column_count {
            attributes.push(("aria-colcount", count.to_string()));
        }
        if let Some(index) = collection.row_index.and_then(|n| n.checked_add(1)) {
            attributes.push(("aria-rowindex", index.to_string()));
        }
        if let Some(index) = collection.column_index.and_then(|n| n.checked_add(1)) {
            attributes.push(("aria-colindex", index.to_string()));
        }
        if let Some(position) = collection.position_in_set {
            attributes.push(("aria-posinset", position.to_string()));
        }
        if let Some(size) = collection.set_size {
            attributes.push(("aria-setsize", size.to_string()));
        }
    }
    if options.emit_aria_live {
        match semantic.live {
            Some(LiveRegion::Polite) => attributes.push(("aria-live", "polite".to_owned())),
            Some(LiveRegion::Assertive) => attributes.push(("aria-live", "assertive".to_owned())),
            None => {}
        }
    }
    if !semantic.described_by.is_empty() {
        attributes.push((
            "aria-describedby",
            semantic
                .described_by
                .iter()
                .copied()
                .map(dom_node_id)
                .collect::<Vec<_>>()
                .join(" "),
        ));
    }
    if let Some(active) = semantic.active_descendant {
        attributes.push(("aria-activedescendant", dom_node_id(active)));
    }
    if semantic.modal {
        attributes.push(("aria-modal", "true".to_owned()));
    }
    if semantic.busy {
        attributes.push(("aria-busy", "true".to_owned()));
    }
    if let Some(language) = &semantic.language {
        attributes.push(("lang", language.clone()));
    }

    let input_checked = (tag == "input"
        && matches!(semantic.role, Role::Checkbox | Role::RadioButton))
    .then(|| checked.unwrap_or(false));
    let input_value = if is_void_control(tag) {
        match semantic.role {
            Role::Slider => clamped_value,
            Role::TextField | Role::TextArea | Role::PasswordField => {
                Some(semantic.value_text.clone().unwrap_or_default())
            }
            _ => None,
        }
    } else {
        None
    };

    let links = if is_void_control(tag) {
        Vec::new()
    } else {
        node.text
            .iter()
            .flat_map(|text| text.links.iter().enumerate())
            .map(|(index, link)| {
                let mut link_attrs = Vec::with_capacity(4);
                link_attrs.push(("role", "link".to_owned()));
                link_attrs.push((DOM_LINK_ATTRIBUTE, index.to_string()));
                if !link.label.is_empty() {
                    link_attrs.push(("aria-label", link.label.clone()));
                }
                if semantic.disabled {
                    link_attrs.push(("aria-disabled", "true".to_owned()));
                }
                DomLinkSpec {
                    index,
                    tag: "a",
                    label: link.label.clone(),
                    bounds: link.bounds,
                    focused: link.focused,
                    attributes: link_attrs,
                }
            })
            .collect()
    };

    DomElementSpec {
        id,
        tag,
        attributes,
        input_checked,
        input_value,
        links,
    }
}
