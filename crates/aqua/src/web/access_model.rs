use std::collections::{HashMap, HashSet};

use aqua_core::{
    Key, LiveRegion, Modifiers, NamedKey, NodeId, NumericRangeSemantics, Role, SemanticNode,
};
use aqua_protocol::{A11yAction, A11yActionData, A11yScroll, AccessTreeUpdate};

pub(crate) const fn tag_for_role(role: &Role) -> &'static str {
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
        Role::Button | Role::Switch => "button",
        Role::Checkbox
        | Role::RadioButton
        | Role::TextField
        | Role::PasswordField
        | Role::Slider => "input",
        Role::ComboBox => "button",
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
}

pub(crate) const fn input_type_for_role(role: &Role) -> Option<&'static str> {
    match role {
        Role::Checkbox => Some("checkbox"),
        Role::RadioButton => Some("radio"),
        Role::TextField => Some("text"),
        Role::PasswordField => Some("password"),
        Role::Slider => Some("range"),
        _ => None,
    }
}

pub(crate) fn is_void_tag(tag: &str) -> bool {
    tag.eq_ignore_ascii_case("input")
}

pub(crate) fn is_natively_focusable_tag(tag: &str) -> bool {
    matches!(tag, "button" | "input" | "a")
}

pub(crate) const fn is_interactive_role(role: &Role) -> bool {
    matches!(
        role,
        Role::Button
            | Role::Checkbox
            | Role::Switch
            | Role::RadioButton
            | Role::TextField
            | Role::PasswordField
            | Role::ComboBox
            | Role::Option
            | Role::Slider
            | Role::Tab
            | Role::MenuItem
            | Role::Link
            | Role::TreeItem
    )
}

pub(crate) fn is_interactive_node(semantic: &SemanticNode) -> bool {
    semantic.focusable || is_interactive_role(&semantic.role) || semantic.scroll.is_some()
}

pub(crate) const fn aria_role(role: &Role, disabled: bool) -> Option<&'static str> {
    match role {
        Role::Text
        | Role::Heading(_)
        | Role::List
        | Role::ListItem
        | Role::Button
        | Role::Checkbox
        | Role::RadioButton
        | Role::TextField
        | Role::PasswordField
        | Role::Slider => None,
        Role::ComboBox => Some("combobox"),
        Role::Link => {
            if disabled {
                Some("link")
            } else {
                None
            }
        }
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
        Role::Image => Some("img"),
        Role::Dialog => Some("dialog"),
        Role::Menu => Some("menu"),
        Role::MenuItem => Some("menuitem"),
    }
}

/// Detects whether an `AccessTreeUpdate` has an active modal scope and returns
/// `(has_active_modal, outside_modal_ancestors)`.
///
/// `UiTree::emit_semantics` already gates out siblings outside the modal scope,
/// leaving only the modal node's strict ancestor chain outside the modal domain.
pub(crate) fn compute_modal_domain(update: &AccessTreeUpdate) -> (bool, HashSet<NodeId>) {
    let Some(modal_id) = update
        .nodes
        .iter()
        .find(|node| node.semantic.modal)
        .map(|node| node.semantic.node)
    else {
        return (false, HashSet::new());
    };
    let mut parents: HashMap<NodeId, NodeId> = HashMap::with_capacity(update.nodes.len());
    for node in &update.nodes {
        for &child in &node.children {
            parents.insert(child, node.semantic.node);
        }
    }
    let mut ancestors = HashSet::new();
    let mut current = parents.get(&modal_id).copied();
    while let Some(parent) = current {
        if !ancestors.insert(parent) {
            break;
        }
        current = parents.get(&parent).copied();
    }
    (true, ancestors)
}

pub(crate) fn tab_index_for_node(
    semantic: &SemanticNode,
    tag: &str,
    in_modal_domain: bool,
) -> Option<&'static str> {
    if semantic.focusable && !semantic.disabled && in_modal_domain {
        Some("0")
    } else if is_natively_focusable_tag(tag) {
        Some("-1")
    } else {
        None
    }
}

pub(crate) fn attributes_for_node(
    semantic: &SemanticNode,
    in_modal_domain: bool,
) -> Vec<(&'static str, Option<String>)> {
    let tag = tag_for_role(&semantic.role);
    let flag = |on: bool| on.then(|| "true".to_owned());
    let labelled =
        !matches!(semantic.role, Role::Text | Role::Heading(_)) && !semantic.label.is_empty();
    let input_type = input_type_for_role(&semantic.role).map(str::to_owned);
    let button_type = (tag == "button").then(|| "button".to_owned());
    let type_attr = input_type.or(button_type);
    let href = (semantic.role == Role::Link && !semantic.disabled).then(|| "#".to_owned());
    let tabindex = tab_index_for_node(semantic, tag, in_modal_domain).map(str::to_owned);
    let numeric = semantic.numeric_range;
    let is_range_input = semantic.role == Role::Slider;
    let live = semantic.live.map(|politeness| match politeness {
        LiveRegion::Polite => "polite".to_owned(),
        LiveRegion::Assertive => "assertive".to_owned(),
    });
    vec![
        (
            "role",
            aria_role(&semantic.role, semantic.disabled).map(str::to_owned),
        ),
        ("type", type_attr),
        ("href", href),
        ("tabindex", tabindex),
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
        ("aria-valuetext", semantic.value_text.clone()),
        ("aria-valuemin", numeric.map(|range| range.min.to_string())),
        ("aria-valuemax", numeric.map(|range| range.max.to_string())),
        (
            "aria-valuenow",
            numeric.map(|range| range.value.to_string()),
        ),
        (
            "min",
            is_range_input
                .then_some(numeric)
                .flatten()
                .map(|range| range.min.to_string()),
        ),
        (
            "max",
            is_range_input
                .then_some(numeric)
                .flatten()
                .map(|range| range.max.to_string()),
        ),
        (
            "step",
            is_range_input
                .then_some(numeric)
                .flatten()
                .filter(|range| range.step > 0.0)
                .map(|range| range.step.to_string()),
        ),
        ("aria-modal", flag(semantic.modal)),
        ("aria-busy", flag(semantic.busy)),
        ("aria-live", live),
        ("lang", semantic.language.clone()),
    ]
}

pub(crate) fn classify_click_action(aria_expanded: Option<&str>) -> A11yAction {
    match aria_expanded {
        Some("false") => A11yAction::Expand,
        Some("true") => A11yAction::Collapse,
        _ => A11yAction::Press,
    }
}

pub(crate) fn classify_numeric_action(
    previous: Option<NumericRangeSemantics>,
    next: f64,
) -> Option<(A11yAction, A11yActionData)> {
    if !next.is_finite() {
        return None;
    }
    if let Some(range) = previous {
        let eps = (range.step.abs() * 1e-4).max(1e-9);
        if (next - range.value).abs() <= eps {
            return None;
        }
        if range.step > 0.0 {
            if (next - (range.value + range.step)).abs() <= eps {
                return Some((A11yAction::Increment, A11yActionData::None));
            }
            if (next - (range.value - range.step)).abs() <= eps {
                return Some((A11yAction::Decrement, A11yActionData::None));
            }
        }
    }
    Some((A11yAction::SetValue, A11yActionData::Numeric(next)))
}

pub(crate) fn classify_text_input_action(
    input_type: Option<&str>,
    data: Option<&str>,
    value: &str,
) -> (A11yAction, A11yActionData) {
    if input_type == Some("insertReplacementText") {
        let replacement = data.unwrap_or(value).to_owned();
        (
            A11yAction::ReplaceSelectedText,
            A11yActionData::Value(replacement),
        )
    } else {
        (
            A11yAction::SetValue,
            A11yActionData::Value(value.to_owned()),
        )
    }
}

pub(crate) fn classify_scroll_key(key: &Key, modifiers: Modifiers) -> Option<A11yScroll> {
    if modifiers.contains(Modifiers::CONTROL)
        || modifiers.contains(Modifiers::ALT)
        || modifiers.contains(Modifiers::LOGO)
    {
        return None;
    }
    match key {
        Key::Named(NamedKey::PageUp) if modifiers.contains(Modifiers::SHIFT) => {
            Some(A11yScroll::Left)
        }
        Key::Named(NamedKey::PageDown) if modifiers.contains(Modifiers::SHIFT) => {
            Some(A11yScroll::Right)
        }
        Key::Named(NamedKey::PageUp) | Key::Named(NamedKey::Up) => Some(A11yScroll::Up),
        Key::Named(NamedKey::PageDown) | Key::Named(NamedKey::Down) => Some(A11yScroll::Down),
        Key::Named(NamedKey::Left) => Some(A11yScroll::Left),
        Key::Named(NamedKey::Right) => Some(A11yScroll::Right),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aqua_core::{Point, RawId};
    use aqua_protocol::A11yNode;

    fn id(index: u32) -> NodeId {
        NodeId::from_raw(RawId {
            index,
            generation: 0,
        })
    }

    fn attr<'a>(attrs: &'a [(&'static str, Option<String>)], name: &str) -> Option<&'a str> {
        attrs
            .iter()
            .find(|(k, _)| *k == name)
            .and_then(|(_, v)| v.as_deref())
    }

    #[test]
    fn native_tags_map_interactive_roles() {
        assert_eq!(tag_for_role(&Role::Button), "button");
        assert_eq!(tag_for_role(&Role::TextField), "input");
        assert_eq!(input_type_for_role(&Role::TextField), Some("text"));
        assert_eq!(tag_for_role(&Role::PasswordField), "input");
        assert_eq!(input_type_for_role(&Role::PasswordField), Some("password"));
        assert_eq!(tag_for_role(&Role::Slider), "input");
        assert_eq!(input_type_for_role(&Role::Slider), Some("range"));
        assert_eq!(tag_for_role(&Role::Checkbox), "input");
        assert_eq!(input_type_for_role(&Role::Checkbox), Some("checkbox"));
        assert_eq!(tag_for_role(&Role::RadioButton), "input");
        assert_eq!(input_type_for_role(&Role::RadioButton), Some("radio"));
        assert_eq!(tag_for_role(&Role::Link), "a");
        assert_eq!(tag_for_role(&Role::ComboBox), "button");
        assert!(is_void_tag("input"));
        assert!(!is_void_tag("button"));

        let mut btn = SemanticNode::new(id(1), Role::Button);
        assert!(is_interactive_node(&btn));
        btn.role = Role::Group;
        assert!(!is_interactive_node(&btn));
        btn.focusable = true;
        assert!(is_interactive_node(&btn));
    }

    #[test]
    fn tabindex_never_positive_and_respects_modal_domain_and_disabled() {
        let mut button = SemanticNode::new(id(1), Role::Button);
        button.focusable = true;

        assert_eq!(tab_index_for_node(&button, "button", true), Some("0"));
        assert_eq!(tab_index_for_node(&button, "button", false), Some("-1"));

        button.disabled = true;
        assert_eq!(tab_index_for_node(&button, "button", true), Some("-1"));

        let mut tab = SemanticNode::new(id(2), Role::Tab);
        tab.focusable = true;
        assert_eq!(tab_index_for_node(&tab, "div", true), Some("0"));
        assert_eq!(tab_index_for_node(&tab, "div", false), None);
    }

    #[test]
    fn modal_domain_identifies_strict_ancestors() {
        let root = id(0);
        let container = id(1);
        let modal = id(2);
        let modal_btn = id(3);

        let mut s_root = SemanticNode::new(root, Role::Group);
        s_root.children = vec![container];
        let mut s_container = SemanticNode::new(container, Role::Group);
        s_container.children = vec![modal];
        let mut s_modal = SemanticNode::new(modal, Role::Dialog);
        s_modal.modal = true;
        s_modal.children = vec![modal_btn];
        let mut s_btn = SemanticNode::new(modal_btn, Role::Button);
        s_btn.focusable = true;

        let make = |semantic: SemanticNode| A11yNode {
            children: semantic.children.clone(),
            semantic,
            text: None,
            bounds: None,
            scroll: Point::new(0.0, 0.0),
        };
        let update = AccessTreeUpdate {
            root,
            focus: modal_btn,
            nodes: vec![make(s_root), make(s_container), make(s_modal), make(s_btn)],
        };

        let (has_modal, outside) = compute_modal_domain(&update);
        assert!(has_modal);
        assert!(outside.contains(&root));
        assert!(outside.contains(&container));
        assert!(!outside.contains(&modal));
        assert!(!outside.contains(&modal_btn));
    }

    #[test]
    fn slider_attributes_and_numeric_action_classification() {
        let mut slider = SemanticNode::new(id(10), Role::Slider);
        slider.focusable = true;
        slider.label = "Volume".to_owned();
        slider.numeric_range = Some(NumericRangeSemantics {
            min: 0.0,
            max: 100.0,
            value: 50.0,
            step: 5.0,
        });

        let attrs = attributes_for_node(&slider, true);
        assert_eq!(attr(&attrs, "type"), Some("range"));
        assert_eq!(attr(&attrs, "aria-valuemin"), Some("0"));
        assert_eq!(attr(&attrs, "aria-valuemax"), Some("100"));
        assert_eq!(attr(&attrs, "aria-valuenow"), Some("50"));
        assert_eq!(attr(&attrs, "min"), Some("0"));
        assert_eq!(attr(&attrs, "max"), Some("100"));
        assert_eq!(attr(&attrs, "step"), Some("5"));
        assert_eq!(attr(&attrs, "tabindex"), Some("0"));

        assert_eq!(
            classify_numeric_action(slider.numeric_range, 55.0),
            Some((A11yAction::Increment, A11yActionData::None))
        );
        assert_eq!(
            classify_numeric_action(slider.numeric_range, 45.0),
            Some((A11yAction::Decrement, A11yActionData::None))
        );
        assert_eq!(
            classify_numeric_action(slider.numeric_range, 80.0),
            Some((A11yAction::SetValue, A11yActionData::Numeric(80.0)))
        );
        assert_eq!(classify_numeric_action(slider.numeric_range, 50.0), None);
    }

    #[test]
    fn click_text_and_scroll_action_classifications() {
        assert_eq!(classify_click_action(None), A11yAction::Press);
        assert_eq!(classify_click_action(Some("false")), A11yAction::Expand);
        assert_eq!(classify_click_action(Some("true")), A11yAction::Collapse);

        assert_eq!(
            classify_text_input_action(Some("insertReplacementText"), Some("world"), "hello world"),
            (
                A11yAction::ReplaceSelectedText,
                A11yActionData::Value("world".to_owned())
            )
        );
        assert_eq!(
            classify_text_input_action(Some("insertText"), Some("a"), "a"),
            (A11yAction::SetValue, A11yActionData::Value("a".to_owned()))
        );

        assert_eq!(
            classify_scroll_key(&Key::Named(NamedKey::PageUp), Modifiers::NONE),
            Some(A11yScroll::Up)
        );
        assert_eq!(
            classify_scroll_key(&Key::Named(NamedKey::PageDown), Modifiers::NONE),
            Some(A11yScroll::Down)
        );
        assert_eq!(
            classify_scroll_key(&Key::Named(NamedKey::PageUp), Modifiers::SHIFT),
            Some(A11yScroll::Left)
        );
        assert_eq!(
            classify_scroll_key(&Key::Named(NamedKey::PageDown), Modifiers::SHIFT),
            Some(A11yScroll::Right)
        );
    }
}
