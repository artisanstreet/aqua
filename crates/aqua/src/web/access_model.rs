use std::collections::{HashMap, HashSet};

use aqua_a11y::{
    dom_tag_with_options, project_dom_node_with_options, DomElementSpec, DomProjectionOptions,
};
use aqua_core::{
    Key, LiveRegion, Modifiers, NamedKey, NodeId, NumericRangeSemantics, Rect, Role, SemanticNode,
};
use aqua_protocol::{A11yAction, A11yActionData, A11yNode, A11yScroll, AccessTreeUpdate};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextLines {
    Single,
    Multiple,
}

const fn projection(in_modal_domain: bool, lines: TextLines) -> DomProjectionOptions {
    DomProjectionOptions::web_mirror(in_modal_domain)
        .with_multiline_text(matches!(lines, TextLines::Multiple))
}

pub(crate) const fn tag_for_role(role: &Role, lines: TextLines) -> &'static str {
    dom_tag_with_options(role, projection(true, lines))
}

pub(crate) fn project_web_node(
    node: &A11yNode,
    in_modal_domain: bool,
    lines: TextLines,
) -> DomElementSpec {
    project_dom_node_with_options(node, projection(in_modal_domain, lines))
}

pub(crate) fn is_void_tag(tag: &str) -> bool {
    matches!(tag, "input" | "textarea")
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Origin {
    pub(crate) x: f32,
    pub(crate) y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Area {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) w: f32,
    pub(crate) h: f32,
}

const SUBPIXELS: f32 = 64.0;

fn snapped(value: f32) -> f32 {
    (value * SUBPIXELS).round() / SUBPIXELS
}

impl Area {
    pub(crate) fn within(bounds: Rect, origin: Origin) -> Self {
        Self {
            x: snapped(bounds.x - origin.x),
            y: snapped(bounds.y - origin.y),
            w: snapped(bounds.w.max(0.0)),
            h: snapped(bounds.h.max(0.0)),
        }
    }
}

pub(crate) fn child_origin(node: &A11yNode, inherited: Origin) -> Origin {
    let corner = node.bounds.map_or(inherited, |bounds| Origin {
        x: bounds.x,
        y: bounds.y,
    });
    match node.semantic.scroll {
        Some(_) => Origin {
            x: corner.x - node.scroll.x,
            y: corner.y - node.scroll.y,
        },
        None => corner,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum InlineContent {
    Spacer {
        width: f64,
        height: f64,
    },
    Run {
        text: String,
        area: Area,
    },
    Link {
        tag: &'static str,
        attributes: Vec<(&'static str, String)>,
        area: Area,
        reachable: bool,
    },
}

pub(crate) fn inline_content(
    node: &A11yNode,
    spec: &DomElementSpec,
    inherited: Origin,
    in_modal_domain: bool,
    density: (f64, f64),
) -> Vec<InlineContent> {
    let origin = child_origin(node, inherited);
    let extent = |bounds: f32, max: f64, density: f64| {
        f64::from(snapped(bounds.max(0.0))) + max.max(0.0) * density
    };
    let spacer = node.semantic.scroll.map(|scroll| {
        let (width, height) = node
            .bounds
            .map_or((0.0, 0.0), |bounds| (bounds.w, bounds.h));
        InlineContent::Spacer {
            width: extent(width, scroll.x_max, density.0),
            height: extent(height, scroll.y_max, density.1),
        }
    });
    let runs = node
        .text
        .iter()
        .flat_map(|text| text.runs.iter())
        .map(|run| InlineContent::Run {
            text: run.content.text.clone(),
            area: Area::within(run.bounds, origin),
        });
    let links = spec.links.iter().map(|link| InlineContent::Link {
        tag: link.tag,
        attributes: link.attributes.clone(),
        area: Area::within(link.bounds, origin),
        reachable: in_modal_domain && !node.semantic.disabled,
    });
    spacer.into_iter().chain(runs).chain(links).collect()
}

pub(crate) const fn is_interactive_role(role: &Role) -> bool {
    matches!(
        role,
        Role::Button
            | Role::Checkbox
            | Role::Switch
            | Role::RadioButton
            | Role::TextField
            | Role::TextArea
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

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct LiveAnnouncementFlush {
    pub(crate) polite: Vec<String>,
    pub(crate) assertive: Vec<String>,
}

#[derive(Debug, Default)]
pub(crate) struct LiveAnnouncementTracker {
    last_announced: HashMap<NodeId, (LiveRegion, String)>,
    pending_polite: Vec<String>,
    pending_assertive: Vec<String>,
}

impl LiveAnnouncementTracker {
    pub(crate) fn begin_frame(&mut self) {
        self.pending_polite.clear();
        self.pending_assertive.clear();
    }

    pub(crate) fn observe(&mut self, id: NodeId, politeness: LiveRegion, message: String) {
        if message.is_empty() {
            self.last_announced.remove(&id);
            return;
        }
        if self
            .last_announced
            .get(&id)
            .is_some_and(|(prev_politeness, prev_msg)| {
                *prev_politeness == politeness && prev_msg == &message
            })
        {
            return;
        }
        self.last_announced
            .insert(id, (politeness, message.clone()));
        match politeness {
            LiveRegion::Polite => self.pending_polite.push(message),
            LiveRegion::Assertive => self.pending_assertive.push(message),
        }
    }

    pub(crate) fn remove(&mut self, id: NodeId) {
        self.last_announced.remove(&id);
    }

    pub(crate) fn flush(&mut self) -> LiveAnnouncementFlush {
        LiveAnnouncementFlush {
            polite: std::mem::take(&mut self.pending_polite),
            assertive: std::mem::take(&mut self.pending_assertive),
        }
    }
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
    use aqua_core::{Point, RawId, Rect};
    use aqua_protocol::{A11yRunContent, A11yText, A11yTextRun};

    fn id(index: u32) -> NodeId {
        NodeId::from_raw(RawId {
            index,
            generation: 0,
        })
    }

    fn make_node(semantic: SemanticNode) -> A11yNode {
        A11yNode {
            children: semantic.children.clone(),
            semantic,
            text: None,
            bounds: None,
            scroll: Point::new(0.0, 0.0),
        }
    }

    fn sample_run(text: &str) -> A11yTextRun {
        let char_lengths: Vec<u8> = text.chars().map(|ch| ch.len_utf8() as u8).collect();
        let count = char_lengths.len();
        A11yTextRun {
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                w: 80.0,
                h: 20.0,
            },
            content: A11yRunContent {
                text: text.to_owned(),
                byte_start: 0,
                character_lengths: char_lengths,
                word_starts: vec![0],
                character_positions: (0..count).map(|i| (i * 8) as f32).collect(),
                character_widths: vec![8.0; count],
                rtl: false,
            }
            .into(),
        }
    }

    #[test]
    fn native_tags_map_interactive_roles() {
        assert_eq!(tag_for_role(&Role::Button, TextLines::Single), "button");
        assert_eq!(tag_for_role(&Role::TextField, TextLines::Single), "input");
        assert_eq!(
            tag_for_role(&Role::PasswordField, TextLines::Single),
            "input"
        );
        assert_eq!(tag_for_role(&Role::Slider, TextLines::Single), "input");
        assert_eq!(tag_for_role(&Role::Checkbox, TextLines::Single), "input");
        assert_eq!(tag_for_role(&Role::RadioButton, TextLines::Single), "input");
        assert_eq!(tag_for_role(&Role::Link, TextLines::Single), "a");
        assert_eq!(tag_for_role(&Role::ComboBox, TextLines::Single), "button");
        assert!(is_void_tag("input"));
        assert!(!is_void_tag("button"));

        let spec_text = project_web_node(
            &make_node(SemanticNode::new(id(1), Role::TextField)),
            true,
            TextLines::Single,
        );
        assert_eq!(spec_text.attribute("type"), Some("text"));
        let spec_pw = project_web_node(
            &make_node(SemanticNode::new(id(2), Role::PasswordField)),
            true,
            TextLines::Single,
        );
        assert_eq!(spec_pw.attribute("type"), Some("password"));
        assert_eq!(spec_pw.attribute("readonly"), None);
        let spec_slider = project_web_node(
            &make_node(SemanticNode::new(id(3), Role::Slider)),
            true,
            TextLines::Single,
        );
        assert_eq!(spec_slider.attribute("type"), Some("range"));
        let spec_cb = project_web_node(
            &make_node(SemanticNode::new(id(4), Role::Checkbox)),
            true,
            TextLines::Single,
        );
        assert_eq!(spec_cb.attribute("type"), Some("checkbox"));
        let spec_radio = project_web_node(
            &make_node(SemanticNode::new(id(5), Role::RadioButton)),
            true,
            TextLines::Single,
        );
        assert_eq!(spec_radio.attribute("type"), Some("radio"));

        let mut btn = SemanticNode::new(id(6), Role::Button);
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

        assert_eq!(
            project_web_node(&make_node(button.clone()), true, TextLines::Single)
                .attribute("tabindex"),
            Some("0")
        );
        assert_eq!(
            project_web_node(&make_node(button.clone()), false, TextLines::Single)
                .attribute("tabindex"),
            Some("-1")
        );

        button.disabled = true;
        assert_eq!(
            project_web_node(&make_node(button), true, TextLines::Single).attribute("tabindex"),
            Some("-1")
        );

        let mut tab = SemanticNode::new(id(2), Role::Tab);
        tab.focusable = true;
        assert_eq!(
            project_web_node(&make_node(tab.clone()), true, TextLines::Single)
                .attribute("tabindex"),
            Some("0")
        );
        assert_eq!(
            project_web_node(&make_node(tab), false, TextLines::Single).attribute("tabindex"),
            None
        );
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

        let update = AccessTreeUpdate {
            root,
            focus: modal_btn,
            nodes: vec![
                make_node(s_root),
                make_node(s_container),
                make_node(s_modal),
                make_node(s_btn),
            ],
        };

        let (has_modal, outside) = compute_modal_domain(&update);
        assert!(has_modal);
        assert!(outside.contains(&root));
        assert!(outside.contains(&container));
        assert!(!outside.contains(&modal));
        assert!(!outside.contains(&modal_btn));
    }

    #[test]
    fn slider_attributes_clamping_and_numeric_action_classification() {
        let mut slider = SemanticNode::new(id(10), Role::Slider);
        slider.focusable = true;
        slider.label = "Volume".to_owned();
        slider.numeric_range = Some(NumericRangeSemantics {
            min: 0.0,
            max: 100.0,
            value: 150.0,
            step: 5.0,
        });

        let spec = project_web_node(&make_node(slider.clone()), true, TextLines::Single);
        assert_eq!(spec.tag, "input");
        assert_eq!(spec.attribute("type"), Some("range"));
        assert_eq!(spec.attribute("role"), None);
        assert_eq!(spec.attribute("aria-valuemin"), Some("0"));
        assert_eq!(spec.attribute("aria-valuemax"), Some("100"));
        assert_eq!(spec.attribute("aria-valuenow"), Some("100"));
        assert_eq!(spec.attribute("min"), Some("0"));
        assert_eq!(spec.attribute("max"), Some("100"));
        assert_eq!(spec.attribute("step"), Some("5"));
        assert_eq!(spec.attribute("tabindex"), Some("0"));
        assert_eq!(spec.input_value.as_deref(), Some("100"));

        slider.numeric_range = Some(NumericRangeSemantics {
            min: 100.0,
            max: 0.0,
            value: 50.0,
            step: 5.0,
        });
        let invalid_spec = project_web_node(&make_node(slider.clone()), true, TextLines::Single);
        assert_eq!(invalid_spec.attribute("aria-valuemin"), None);
        assert_eq!(invalid_spec.attribute("min"), None);
        assert_eq!(invalid_spec.input_value, None);

        slider.numeric_range = Some(NumericRangeSemantics {
            min: 0.0,
            max: 100.0,
            value: 50.0,
            step: 5.0,
        });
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
    fn unified_web_projection_preserves_headings_switch_radio_decorative_images_and_suppresses_live(
    ) {
        let mut heading = SemanticNode::new(id(20), Role::Heading(2));
        heading.label = "Overview".to_owned();
        let heading_node = make_node(heading);
        let label_only = project_web_node(&heading_node, true, TextLines::Single);
        assert_eq!(label_only.tag, "h2");
        assert_eq!(label_only.attribute("aria-label"), Some("Overview"));

        let mut heading_with_runs = heading_node;
        heading_with_runs.text = Some(A11yText {
            runs: vec![sample_run("Overview")],
            selection: None,
            selection_enabled: false,
            links: Vec::new(),
        });
        assert_eq!(
            project_web_node(&heading_with_runs, true, TextLines::Single).attribute("aria-label"),
            None
        );

        let mut switch = SemanticNode::new(id(21), Role::Switch);
        switch.selected = true;
        let switch_spec = project_web_node(&make_node(switch), true, TextLines::Single);
        assert_eq!(switch_spec.tag, "button");
        assert_eq!(switch_spec.attribute("role"), Some("switch"));
        assert_eq!(switch_spec.attribute("aria-checked"), Some("true"));
        assert_eq!(switch_spec.input_checked, None);

        let mut radio = SemanticNode::new(id(22), Role::RadioButton);
        radio.selected = true;
        let radio_spec = project_web_node(&make_node(radio), true, TextLines::Single);
        assert_eq!(radio_spec.tag, "input");
        assert_eq!(radio_spec.attribute("type"), Some("radio"));
        assert_eq!(radio_spec.attribute("role"), None);
        assert_eq!(radio_spec.attribute("aria-checked"), Some("true"));
        assert_eq!(radio_spec.input_checked, Some(true));

        let decorative = SemanticNode::new(id(23), Role::Image);
        let decorative_spec = project_web_node(&make_node(decorative), true, TextLines::Single);
        assert_eq!(decorative_spec.attribute("role"), None);
        assert_eq!(decorative_spec.attribute("aria-hidden"), Some("true"));

        let mut labeled_img = SemanticNode::new(id(24), Role::Image);
        labeled_img.label = "Diagram".to_owned();
        let labeled_spec = project_web_node(&make_node(labeled_img), true, TextLines::Single);
        assert_eq!(labeled_spec.attribute("role"), Some("img"));
        assert_eq!(labeled_spec.attribute("aria-hidden"), None);

        let mut status = SemanticNode::new(id(25), Role::Text);
        status.live = Some(LiveRegion::Polite);
        let status_spec = project_web_node(&make_node(status), true, TextLines::Single);
        assert_eq!(status_spec.attribute("aria-live"), None);
        assert!(status_spec
            .attribute_updates()
            .any(|(k, v)| k == "aria-live" && v.is_none()));
    }

    #[test]
    fn live_announcement_tracker_queues_per_channel_and_deduplicates() {
        let mut tracker = LiveAnnouncementTracker::default();
        let status_a = id(1);
        let status_b = id(2);
        let alert_a = id(3);

        tracker.begin_frame();
        tracker.observe(status_a, LiveRegion::Polite, "Saved".to_owned());
        tracker.observe(status_b, LiveRegion::Polite, "3 items synced".to_owned());
        tracker.observe(alert_a, LiveRegion::Assertive, "Disk full".to_owned());
        let flush = tracker.flush();
        assert_eq!(
            flush,
            LiveAnnouncementFlush {
                polite: vec!["Saved".to_owned(), "3 items synced".to_owned()],
                assertive: vec!["Disk full".to_owned()],
            }
        );

        tracker.begin_frame();
        tracker.observe(status_a, LiveRegion::Polite, "Saved".to_owned());
        tracker.observe(status_b, LiveRegion::Polite, "3 items synced".to_owned());
        tracker.observe(alert_a, LiveRegion::Assertive, "Disk full".to_owned());
        assert_eq!(tracker.flush(), LiveAnnouncementFlush::default());

        tracker.begin_frame();
        tracker.observe(status_a, LiveRegion::Polite, String::new());
        assert_eq!(tracker.flush(), LiveAnnouncementFlush::default());

        tracker.begin_frame();
        tracker.observe(status_a, LiveRegion::Polite, "Saved".to_owned());
        assert_eq!(
            tracker.flush(),
            LiveAnnouncementFlush {
                polite: vec!["Saved".to_owned()],
                assertive: Vec::new(),
            }
        );

        tracker.begin_frame();
        tracker.observe(status_a, LiveRegion::Assertive, "Saved".to_owned());
        assert_eq!(
            tracker.flush(),
            LiveAnnouncementFlush {
                polite: Vec::new(),
                assertive: vec!["Saved".to_owned()],
            }
        );

        tracker.remove(status_b);
        tracker.begin_frame();
        tracker.observe(status_b, LiveRegion::Polite, "3 items synced".to_owned());
        assert_eq!(
            tracker.flush(),
            LiveAnnouncementFlush {
                polite: vec!["3 items synced".to_owned()],
                assertive: Vec::new(),
            }
        );
    }

    #[test]
    fn click_and_scroll_action_classifications() {
        assert_eq!(classify_click_action(None), A11yAction::Press);
        assert_eq!(classify_click_action(Some("false")), A11yAction::Expand);
        assert_eq!(classify_click_action(Some("true")), A11yAction::Collapse);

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
