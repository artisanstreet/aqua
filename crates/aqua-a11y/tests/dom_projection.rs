use accesskit::{Live as AkLive, Role as AkRole, Toggled};
use aqua_a11y::{
    dom_action_for_click, dom_inline_child_count, dom_node_id, dom_node_key, dom_tag,
    dom_tag_with_options, pack_node_id, parse_dom_node_key, project_dom_node,
    project_dom_node_with_options, A11yTree, DomProjectionOptions, DOM_LINK_ATTRIBUTE,
    MANAGED_ATTRIBUTES,
};
use aqua_core::{
    CollectionSemantics, LiveRegion, NodeId, NumericRangeSemantics, Point, RawId, Rect, Role,
    ScrollSemantics, SemanticNode,
};
use aqua_protocol::{
    A11yAction, A11yActionData, A11yLink, A11yNode, A11yRunContent, A11yText, A11yTextRun,
};

fn id(index: u32, generation: u32) -> NodeId {
    NodeId::from_raw(RawId { index, generation })
}

fn node(index: u32, role: Role) -> A11yNode {
    let node_id = id(index, 1);
    let bounds = Rect {
        x: 10.0,
        y: 20.0,
        w: 120.0,
        h: 30.0,
    };
    A11yNode {
        semantic: SemanticNode {
            bounds: Some(bounds),
            ..SemanticNode::new(node_id, role)
        },
        bounds: Some(bounds),
        scroll: Point::ZERO,
        children: Vec::new(),
        text: None,
    }
}

fn sample_run(text: &str) -> A11yTextRun {
    let char_lengths: Vec<u8> = text.chars().map(|ch| ch.len_utf8() as u8).collect();
    let count = char_lengths.len();
    A11yTextRun {
        bounds: Rect {
            x: 10.0,
            y: 20.0,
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
fn deterministic_ids_keys_and_active_descendant_round_trip() {
    let option = id(42, 7);
    let mut combo = node(3, Role::ComboBox);
    combo.semantic.active_descendant = Some(option);

    let spec = project_dom_node(&combo);
    assert_eq!(spec.id, "aqua-node-3-1");
    assert_eq!(spec.attribute("id"), Some("aqua-node-3-1"));
    assert_eq!(
        spec.attribute("aria-activedescendant"),
        Some("aqua-node-42-7")
    );
    assert_eq!(dom_node_id(option), "aqua-node-42-7");
    assert_eq!(parse_dom_node_key(&dom_node_key(option)), Some(option));
    assert_eq!(parse_dom_node_key("invalid"), None);
}

#[test]
fn numeric_range_validates_clamps_and_rejects_invalid_ranges() {
    let mut slider = node(1, Role::Slider);
    slider.semantic.label = "Volume".into();
    slider.semantic.numeric_range = Some(NumericRangeSemantics {
        min: 0.0,
        max: 100.0,
        value: 145.0,
        step: 5.0,
    });
    let spec = project_dom_node(&slider);
    assert_eq!(spec.attribute("role"), Some("slider"));
    assert_eq!(spec.attribute("aria-valuemin"), Some("0"));
    assert_eq!(spec.attribute("aria-valuemax"), Some("100"));
    assert_eq!(spec.attribute("aria-valuenow"), Some("100"));

    // Negative zero normalizes to "0"
    slider.semantic.numeric_range = Some(NumericRangeSemantics {
        min: -0.0,
        max: 10.0,
        value: -0.0,
        step: 1.0,
    });
    let spec = project_dom_node(&slider);
    assert_eq!(spec.attribute("aria-valuemin"), Some("0"));
    assert_eq!(spec.attribute("aria-valuenow"), Some("0"));

    // Invalid ranges (min > max, non-positive step, NaN, infinity) are omitted
    for invalid in [
        NumericRangeSemantics {
            min: 10.0,
            max: 5.0,
            value: 7.0,
            step: 1.0,
        },
        NumericRangeSemantics {
            min: 0.0,
            max: 10.0,
            value: 5.0,
            step: 0.0,
        },
        NumericRangeSemantics {
            min: 0.0,
            max: 10.0,
            value: 5.0,
            step: -1.0,
        },
        NumericRangeSemantics {
            min: f64::NAN,
            max: 10.0,
            value: 5.0,
            step: 1.0,
        },
        NumericRangeSemantics {
            min: 0.0,
            max: f64::INFINITY,
            value: 5.0,
            step: 1.0,
        },
    ] {
        slider.semantic.numeric_range = Some(invalid);
        let spec = project_dom_node(&slider);
        assert_eq!(spec.attribute("aria-valuemin"), None);
        assert_eq!(spec.attribute("aria-valuemax"), None);
        assert_eq!(spec.attribute("aria-valuenow"), None);
    }
}

#[test]
fn level_and_collection_indices_follow_aria_conventions() {
    let mut cell = node(10, Role::Cell);
    cell.semantic.level = Some(3);
    cell.semantic.collection = Some(CollectionSemantics {
        row_count: Some(25),
        column_count: Some(4),
        row_index: Some(0),
        column_index: Some(2),
        position_in_set: Some(1),
        set_size: Some(10),
    });

    let spec = project_dom_node(&cell);
    assert_eq!(spec.attribute("aria-level"), Some("3"));
    assert_eq!(spec.attribute("aria-rowcount"), Some("25"));
    assert_eq!(spec.attribute("aria-colcount"), Some("4"));
    // 0-based row_index / column_index become 1-based ARIA indices
    assert_eq!(spec.attribute("aria-rowindex"), Some("1"));
    assert_eq!(spec.attribute("aria-colindex"), Some("3"));
    // 1-based position_in_set stays unchanged
    assert_eq!(spec.attribute("aria-posinset"), Some("1"));
    assert_eq!(spec.attribute("aria-setsize"), Some("10"));
}

#[test]
fn live_regions_project_polite_and_assertive() {
    let mut status = node(1, Role::Text);
    status.semantic.live = Some(LiveRegion::Polite);
    assert_eq!(
        project_dom_node(&status).attribute("aria-live"),
        Some("polite")
    );

    status.semantic.live = Some(LiveRegion::Assertive);
    assert_eq!(
        project_dom_node(&status).attribute("aria-live"),
        Some("assertive")
    );

    status.semantic.live = None;
    assert_eq!(project_dom_node(&status).attribute("aria-live"), None);
}

#[test]
fn switch_and_radio_button_fall_back_from_checked_to_selected() {
    for role in [Role::Switch, Role::RadioButton] {
        let mut control = node(1, role);
        control.semantic.selected = false;
        assert_eq!(
            project_dom_node(&control).attribute("aria-checked"),
            Some("false")
        );

        control.semantic.selected = true;
        assert_eq!(
            project_dom_node(&control).attribute("aria-checked"),
            Some("true")
        );

        // Explicit checked takes precedence over selected
        control.semantic.checked = Some(false);
        assert_eq!(
            project_dom_node(&control).attribute("aria-checked"),
            Some("false")
        );
    }

    // Checkbox does not fall back to selected when checked is None
    let mut checkbox = node(2, Role::Checkbox);
    checkbox.semantic.selected = true;
    assert_eq!(project_dom_node(&checkbox).attribute("aria-checked"), None);
    checkbox.semantic.checked = Some(true);
    assert_eq!(
        project_dom_node(&checkbox).attribute("aria-checked"),
        Some("true")
    );
}

#[test]
fn heading_emits_aria_label_only_when_label_is_present_and_text_has_no_runs() {
    let mut heading = node(1, Role::Heading(2));
    heading.semantic.label = "Section Title".into();

    // Label-only heading without runs emits aria-label
    let spec = project_dom_node(&heading);
    assert_eq!(spec.tag, "h2");
    assert_eq!(spec.attribute("role"), None);
    assert_eq!(spec.attribute("aria-label"), Some("Section Title"));

    // Heading with runs relies on child text runs rather than duplicating aria-label
    heading.text = Some(A11yText {
        runs: vec![sample_run("Section Title")],
        selection: None,
        selection_enabled: false,
        links: Vec::new(),
    });
    let spec_with_runs = project_dom_node(&heading);
    assert_eq!(spec_with_runs.attribute("aria-label"), None);

    // Empty label without runs emits no aria-label
    heading.text = None;
    heading.semantic.label.clear();
    assert_eq!(project_dom_node(&heading).attribute("aria-label"), None);
}

#[test]
fn decorative_image_is_hidden_while_labeled_or_text_backed_image_keeps_role_img() {
    let mut image = node(1, Role::Image);
    let decorative = project_dom_node(&image);
    assert_eq!(decorative.tag, "div");
    assert_eq!(decorative.attribute("role"), None);
    assert_eq!(decorative.attribute("aria-hidden"), Some("true"));
    assert_eq!(decorative.attribute("aria-label"), None);

    // Labeled image gets role="img" and aria-label, without aria-hidden
    image.semantic.label = "Company logo".into();
    let labeled = project_dom_node(&image);
    assert_eq!(labeled.attribute("role"), Some("img"));
    assert_eq!(labeled.attribute("aria-hidden"), None);
    assert_eq!(labeled.attribute("aria-label"), Some("Company logo"));

    // Image with empty label but text runs is not decorative
    image.semantic.label.clear();
    image.text = Some(A11yText {
        runs: vec![sample_run("Fallback text")],
        selection: None,
        selection_enabled: false,
        links: Vec::new(),
    });
    let with_runs = project_dom_node(&image);
    assert_eq!(with_runs.attribute("role"), Some("img"));
    assert_eq!(with_runs.attribute("aria-hidden"), None);
}

#[test]
fn password_field_renders_readonly_non_tabbable_password_input() {
    let mut password = node(5, Role::PasswordField);
    password.semantic.label = "Password".into();
    password.semantic.description = Some("At least 12 characters".into());

    let spec = project_dom_node(&password);
    assert_eq!(spec.tag, "input");
    assert_eq!(spec.attribute("type"), Some("password"));
    assert_eq!(spec.attribute("readonly"), Some(""));
    assert_eq!(spec.attribute("tabindex"), Some("-1"));
    assert_eq!(spec.attribute("role"), None);
    assert_eq!(spec.attribute("aria-label"), Some("Password"));
    assert_eq!(
        spec.attribute("aria-description"),
        Some("At least 12 characters")
    );
    assert_eq!(dom_inline_child_count(&password), 0);
}

#[test]
fn inline_links_project_to_anchor_descriptors_and_dispatch_custom_index() {
    let mut item = node(7, Role::Text);
    item.text = Some(A11yText {
        runs: vec![sample_run("See docs and guide")],
        selection: None,
        selection_enabled: false,
        links: vec![
            A11yLink {
                label: "docs".into(),
                bounds: Rect {
                    x: 34.0,
                    y: 20.0,
                    w: 28.0,
                    h: 20.0,
                },
                focused: false,
            },
            A11yLink {
                label: "guide".into(),
                bounds: Rect {
                    x: 90.0,
                    y: 20.0,
                    w: 32.0,
                    h: 20.0,
                },
                focused: true,
            },
        ],
    });

    let spec = project_dom_node(&item);
    assert_eq!(spec.links.len(), 2);
    assert_eq!(dom_inline_child_count(&item), 3); // 1 run + 2 links

    assert_eq!(spec.links[0].tag, "a");
    assert_eq!(spec.links[0].index, 0);
    assert_eq!(spec.links[0].attribute("role"), Some("link"));
    assert_eq!(spec.links[0].attribute("aria-label"), Some("docs"));
    assert_eq!(spec.links[0].attribute(DOM_LINK_ATTRIBUTE), Some("0"));

    assert_eq!(spec.links[1].tag, "a");
    assert_eq!(spec.links[1].index, 1);
    assert!(spec.links[1].focused);
    assert_eq!(spec.links[1].attribute("role"), Some("link"));
    assert_eq!(spec.links[1].attribute("aria-label"), Some("guide"));
    assert_eq!(spec.links[1].attribute(DOM_LINK_ATTRIBUTE), Some("1"));

    // Click action translation
    let owner_key = dom_node_key(item.semantic.node);
    let link_action = dom_action_for_click(&owner_key, Some("1")).unwrap();
    assert_eq!(link_action.node, item.semantic.node);
    assert_eq!(link_action.action, A11yAction::Press);
    assert_eq!(link_action.data, A11yActionData::Custom(1));

    let node_action = dom_action_for_click(&owner_key, None).unwrap();
    assert_eq!(node_action.node, item.semantic.node);
    assert_eq!(node_action.action, A11yAction::Press);
    assert_eq!(node_action.data, A11yActionData::None);

    // Invalid link index is rejected
    assert_eq!(dom_action_for_click(&owner_key, Some("-1")), None);
    assert_eq!(dom_action_for_click(&owner_key, Some("abc")), None);
}

#[test]
fn every_semantic_node_field_and_managed_attribute_is_covered() {
    let target = id(99, 2);
    let mut item = node(12, Role::TreeItem);
    item.semantic.label = "Documents".into();
    item.semantic.description = Some("Folder with 4 items".into());
    item.semantic.focused = true;
    item.semantic.disabled = true;
    item.semantic.selected = true;
    item.semantic.checked = Some(true);
    item.semantic.value_text = Some("4 items".into());
    item.semantic.numeric_range = Some(NumericRangeSemantics {
        min: 1.0,
        max: 10.0,
        value: 4.0,
        step: 1.0,
    });
    item.semantic.expanded = Some(true);
    item.semantic.level = Some(2);
    item.semantic.children = vec![target];
    item.semantic.collection = Some(CollectionSemantics {
        row_count: Some(10),
        column_count: Some(2),
        row_index: Some(3),
        column_index: Some(0),
        position_in_set: Some(4),
        set_size: Some(10),
    });
    item.semantic.focusable = true;
    item.semantic.live = Some(LiveRegion::Polite);
    item.semantic.busy = true;
    item.semantic.modal = true;
    item.semantic.language = Some("en-US".into());
    item.semantic.scroll = Some(ScrollSemantics {
        x: 0.0,
        y: 12.0,
        x_max: 0.0,
        y_max: 120.0,
    });
    item.semantic.active_descendant = Some(target);

    let spec = project_dom_node(&item);
    assert_eq!(spec.attribute("id"), Some("aqua-node-12-1"));
    assert_eq!(spec.attribute("role"), Some("treeitem"));
    assert_eq!(spec.attribute("aria-label"), Some("Documents"));
    assert_eq!(
        spec.attribute("aria-description"),
        Some("Folder with 4 items")
    );
    assert_eq!(spec.attribute("aria-disabled"), Some("true"));
    assert_eq!(spec.attribute("aria-selected"), Some("true"));
    assert_eq!(spec.attribute("aria-checked"), Some("true"));
    assert_eq!(spec.attribute("aria-expanded"), Some("true"));
    assert_eq!(spec.attribute("aria-valuetext"), Some("4 items"));
    assert_eq!(spec.attribute("aria-valuemin"), Some("1"));
    assert_eq!(spec.attribute("aria-valuemax"), Some("10"));
    assert_eq!(spec.attribute("aria-valuenow"), Some("4"));
    assert_eq!(spec.attribute("aria-level"), Some("2"));
    assert_eq!(spec.attribute("aria-rowcount"), Some("10"));
    assert_eq!(spec.attribute("aria-colcount"), Some("2"));
    assert_eq!(spec.attribute("aria-rowindex"), Some("4"));
    assert_eq!(spec.attribute("aria-colindex"), Some("1"));
    assert_eq!(spec.attribute("aria-posinset"), Some("4"));
    assert_eq!(spec.attribute("aria-setsize"), Some("10"));
    assert_eq!(spec.attribute("aria-live"), Some("polite"));
    assert_eq!(
        spec.attribute("aria-activedescendant"),
        Some("aqua-node-99-2")
    );
    assert_eq!(spec.attribute("aria-modal"), Some("true"));
    assert_eq!(spec.attribute("aria-busy"), Some("true"));
    assert_eq!(spec.attribute("lang"), Some("en-US"));

    // Every emitted attribute must be tracked in MANAGED_ATTRIBUTES so stale values are removed
    for (name, _) in &spec.attributes {
        assert!(
            MANAGED_ATTRIBUTES.contains(name),
            "attribute {name} missing from MANAGED_ATTRIBUTES"
        );
    }
    let updates: Vec<_> = spec.attribute_updates().collect();
    assert_eq!(updates.len(), MANAGED_ATTRIBUTES.len());
    assert!(updates
        .iter()
        .any(|(name, value)| *name == "aria-hidden" && value.is_none()));
}

#[test]
fn parity_with_accesskit_tree_across_all_roles_states_and_inline_links() {
    let all_roles = [
        Role::Text,
        Role::PasswordField,
        Role::ComboBox,
        Role::Option,
        Role::Separator,
        Role::Tooltip,
        Role::Group,
        Role::Button,
        Role::Checkbox,
        Role::Switch,
        Role::RadioButton,
        Role::TextField,
        Role::Heading(1),
        Role::Heading(2),
        Role::Heading(3),
        Role::Heading(4),
        Role::Heading(5),
        Role::Heading(6),
        Role::List,
        Role::ListBox,
        Role::RadioGroup,
        Role::ListItem,
        Role::Tree,
        Role::TreeItem,
        Role::Table,
        Role::Row,
        Role::ColumnHeader,
        Role::Cell,
        Role::Slider,
        Role::ProgressIndicator,
        Role::TabList,
        Role::Tab,
        Role::Image,
        Role::ScrollRegion,
        Role::Dialog,
        Role::Menu,
        Role::MenuItem,
        Role::Link,
    ];

    let mut root = node(0, Role::Group);
    let mut items = Vec::with_capacity(all_roles.len() + 1);
    let mut child_ids = Vec::with_capacity(all_roles.len());

    for (idx, role) in all_roles.iter().copied().enumerate() {
        let mut item = node((idx + 1) as u32, role);
        item.semantic.label = format!("item-{idx}");
        item.semantic.description = Some(format!("desc-{idx}"));
        item.semantic.disabled = idx % 2 == 0;
        item.semantic.expanded = Some(idx % 3 == 0);
        item.semantic.level = Some((idx % 4) + 1);
        item.semantic.busy = idx % 5 == 0;
        item.semantic.modal = role == Role::Dialog;
        item.semantic.language = Some("en".into());
        item.semantic.live = match idx % 3 {
            1 => Some(LiveRegion::Polite),
            2 => Some(LiveRegion::Assertive),
            _ => None,
        };
        if matches!(role, Role::Switch | Role::RadioButton) {
            item.semantic.selected = true;
        } else if role == Role::Checkbox {
            item.semantic.checked = Some(true);
        } else if matches!(
            role,
            Role::Option | Role::Tab | Role::TreeItem | Role::Row | Role::Cell
        ) {
            item.semantic.selected = true;
        }
        if matches!(role, Role::Slider | Role::ProgressIndicator) {
            item.semantic.numeric_range = Some(NumericRangeSemantics {
                min: 0.0,
                max: 50.0,
                value: 25.0,
                step: 1.0,
            });
            item.semantic.value_text = Some("50%".into());
        }
        if matches!(role, Role::Table | Role::Row | Role::Cell | Role::ListItem) {
            item.semantic.collection = Some(CollectionSemantics {
                row_count: Some(5),
                column_count: Some(3),
                row_index: Some(1),
                column_index: Some(2),
                position_in_set: Some(2),
                set_size: Some(5),
            });
        }
        if role == Role::ComboBox {
            item.semantic.active_descendant = Some(id((idx + 2) as u32, 1));
        }
        if role == Role::Text {
            item.text = Some(A11yText {
                runs: vec![sample_run("Visit link")],
                selection: None,
                selection_enabled: false,
                links: vec![A11yLink {
                    label: "link".into(),
                    bounds: Rect {
                        x: 40.0,
                        y: 20.0,
                        w: 30.0,
                        h: 20.0,
                    },
                    focused: false,
                }],
            });
        }
        child_ids.push(item.semantic.node);
        items.push(item);
    }

    root.children = child_ids;
    let mut all_nodes = vec![root];
    all_nodes.extend(items);

    let mut tree = A11yTree::default();
    let update = tree.build(
        all_nodes[0].semantic.node,
        all_nodes[0].semantic.node,
        &all_nodes,
    );

    for item in &all_nodes[1..] {
        let ak_id = pack_node_id(item.semantic.node);
        let (_, ak_node) = update
            .nodes
            .iter()
            .find(|(id, _)| *id == ak_id)
            .expect("AccessKit node present");
        let spec = project_dom_node(item);

        // Tag & role parity
        assert_eq!(spec.tag, dom_tag(&item.semantic.role));
        if ak_node.role() == AkRole::PasswordInput {
            assert_eq!(spec.tag, "input");
            assert_eq!(spec.attribute("type"), Some("password"));
            assert_eq!(spec.attribute("readonly"), Some(""));
            assert_eq!(spec.attribute("role"), None);
        }

        // Description, disabled, modal, busy, language
        assert_eq!(spec.attribute("aria-description"), ak_node.description());
        assert_eq!(
            spec.attribute("aria-disabled") == Some("true"),
            ak_node.is_disabled()
        );
        assert_eq!(
            spec.attribute("aria-modal") == Some("true"),
            ak_node.is_modal()
        );
        assert_eq!(
            spec.attribute("aria-busy") == Some("true"),
            ak_node.is_busy()
        );
        assert_eq!(spec.attribute("lang"), ak_node.language());

        // Live region parity
        let expected_live = match ak_node.live() {
            Some(AkLive::Polite) => Some("polite"),
            Some(AkLive::Assertive) => Some("assertive"),
            _ => None,
        };
        assert_eq!(spec.attribute("aria-live"), expected_live);

        // Checked / toggled parity
        let expected_checked = match ak_node.toggled() {
            Some(Toggled::True) => Some("true"),
            Some(Toggled::False) => Some("false"),
            _ => None,
        };
        assert_eq!(spec.attribute("aria-checked"), expected_checked);

        // Expanded parity
        assert_eq!(
            spec.attribute("aria-expanded"),
            ak_node
                .is_expanded()
                .map(|v| if v { "true" } else { "false" })
        );

        assert_eq!(
            spec.attribute("aria-level")
                .and_then(|s| s.parse::<usize>().ok()),
            ak_node.level().map(|level| level + 1)
        );

        // Numeric range parity
        assert_eq!(
            spec.attribute("aria-valuemin")
                .and_then(|s| s.parse::<f64>().ok()),
            ak_node.min_numeric_value()
        );
        assert_eq!(
            spec.attribute("aria-valuemax")
                .and_then(|s| s.parse::<f64>().ok()),
            ak_node.max_numeric_value()
        );
        assert_eq!(
            spec.attribute("aria-valuenow")
                .and_then(|s| s.parse::<f64>().ok()),
            ak_node.numeric_value()
        );

        // Collection parity (AccessKit uses 0-based row/col/posinset; ARIA uses 1-based)
        assert_eq!(
            spec.attribute("aria-rowcount")
                .and_then(|s| s.parse::<usize>().ok()),
            ak_node.row_count()
        );
        assert_eq!(
            spec.attribute("aria-colcount")
                .and_then(|s| s.parse::<usize>().ok()),
            ak_node.column_count()
        );
        assert_eq!(
            spec.attribute("aria-rowindex")
                .and_then(|s| s.parse::<usize>().ok()),
            ak_node.row_index().map(|i| i + 1)
        );
        assert_eq!(
            spec.attribute("aria-colindex")
                .and_then(|s| s.parse::<usize>().ok()),
            ak_node.column_index().map(|i| i + 1)
        );
        assert_eq!(
            spec.attribute("aria-setsize")
                .and_then(|s| s.parse::<usize>().ok()),
            ak_node.size_of_set()
        );
        assert_eq!(
            spec.attribute("aria-posinset")
                .and_then(|s| s.parse::<usize>().ok()),
            ak_node.position_in_set().map(|i| i + 1)
        );

        // Active descendant parity
        assert_eq!(
            spec.attribute("aria-activedescendant").is_some(),
            ak_node.active_descendant().is_some()
        );

        // Inline link count parity
        let ak_link_count = ak_node
            .children()
            .iter()
            .filter(|child_id| {
                update
                    .nodes
                    .iter()
                    .find(|(id, _)| id == *child_id)
                    .is_some_and(|(_, child)| child.role() == AkRole::Link)
            })
            .count();
        assert_eq!(spec.links.len(), ak_link_count);

        // Every emitted attribute must be in MANAGED_ATTRIBUTES
        for (name, _) in &spec.attributes {
            assert!(
                MANAGED_ATTRIBUTES.contains(name),
                "unmanaged attribute {name} emitted for role {:?}",
                item.semantic.role
            );
        }
    }
}

#[test]
fn web_mirror_options_project_native_controls_modal_tabindex_and_suppress_aria_live() {
    let options = DomProjectionOptions::web_mirror(true);
    let outside_modal = DomProjectionOptions::web_mirror(false);

    // Native button with modal domain tabindex gating
    let mut button = node(1, Role::Button);
    button.semantic.label = "Submit".into();
    button.semantic.focusable = true;
    let spec = project_dom_node_with_options(&button, options);
    assert_eq!(spec.tag, "button");
    assert_eq!(dom_tag_with_options(&Role::Button, options), "button");
    assert_eq!(spec.attribute("type"), Some("button"));
    assert_eq!(spec.attribute("role"), None);
    assert_eq!(spec.attribute("tabindex"), Some("0"));
    assert_eq!(spec.attribute("aria-label"), Some("Submit"));
    assert_eq!(spec.input_checked, None);
    assert_eq!(spec.input_value, None);

    let outside_spec = project_dom_node_with_options(&button, outside_modal);
    assert_eq!(outside_spec.attribute("tabindex"), Some("-1"));

    // Label-only heading preserves aria-label in native mode
    let mut heading = node(2, Role::Heading(3));
    heading.semantic.label = "Details".into();
    let heading_spec = project_dom_node_with_options(&heading, options);
    assert_eq!(heading_spec.tag, "h3");
    assert_eq!(heading_spec.attribute("aria-label"), Some("Details"));

    // Switch and RadioButton fall back to semantic.selected and drive input_checked
    let mut switch = node(3, Role::Switch);
    switch.semantic.label = "Dark mode".into();
    switch.semantic.selected = true;
    let switch_spec = project_dom_node_with_options(&switch, options);
    assert_eq!(switch_spec.tag, "button");
    assert_eq!(switch_spec.attribute("type"), Some("button"));
    assert_eq!(switch_spec.attribute("role"), Some("switch"));
    assert_eq!(switch_spec.attribute("aria-checked"), Some("true"));
    assert_eq!(switch_spec.input_checked, None);

    let mut radio = node(4, Role::RadioButton);
    radio.semantic.label = "Option A".into();
    radio.semantic.selected = true;
    let radio_spec = project_dom_node_with_options(&radio, options);
    assert_eq!(radio_spec.tag, "input");
    assert_eq!(radio_spec.attribute("type"), Some("radio"));
    assert_eq!(radio_spec.attribute("role"), None);
    assert_eq!(radio_spec.attribute("aria-checked"), Some("true"));
    assert_eq!(radio_spec.input_checked, Some(true));

    // Slider clamps and validates numeric range for both ARIA and native HTML attributes/value
    let mut slider = node(5, Role::Slider);
    slider.semantic.label = "Volume".into();
    slider.semantic.focusable = true;
    slider.semantic.numeric_range = Some(NumericRangeSemantics {
        min: 0.0,
        max: 100.0,
        value: 140.0,
        step: 5.0,
    });
    let slider_spec = project_dom_node_with_options(&slider, options);
    assert_eq!(slider_spec.tag, "input");
    assert_eq!(slider_spec.attribute("type"), Some("range"));
    assert_eq!(slider_spec.attribute("role"), None);
    assert_eq!(slider_spec.attribute("min"), Some("0"));
    assert_eq!(slider_spec.attribute("max"), Some("100"));
    assert_eq!(slider_spec.attribute("step"), Some("5"));
    assert_eq!(slider_spec.attribute("aria-valuemin"), Some("0"));
    assert_eq!(slider_spec.attribute("aria-valuemax"), Some("100"));
    assert_eq!(slider_spec.attribute("aria-valuenow"), Some("100"));
    assert_eq!(slider_spec.input_value.as_deref(), Some("100"));

    // Invalid slider range omits min/max/step and input_value
    slider.semantic.numeric_range = Some(NumericRangeSemantics {
        min: 0.0,
        max: 100.0,
        value: f64::NAN,
        step: 5.0,
    });
    let invalid_slider = project_dom_node_with_options(&slider, options);
    assert_eq!(invalid_slider.attribute("min"), None);
    assert_eq!(invalid_slider.attribute("max"), None);
    assert_eq!(invalid_slider.attribute("step"), None);
    assert_eq!(invalid_slider.attribute("aria-valuenow"), None);
    assert_eq!(invalid_slider.input_value, None);

    // PasswordField in native mode omits readonly and populates input_value
    let mut pw = node(6, Role::PasswordField);
    pw.semantic.focusable = true;
    pw.semantic.value_text = Some("secret".into());
    let pw_spec = project_dom_node_with_options(&pw, options);
    assert_eq!(pw_spec.tag, "input");
    assert_eq!(pw_spec.attribute("type"), Some("password"));
    assert_eq!(pw_spec.attribute("readonly"), None);
    assert_eq!(pw_spec.attribute("tabindex"), Some("0"));
    assert_eq!(pw_spec.input_value.as_deref(), Some("secret"));

    // Link emits href="#" when enabled and role="link" without href when disabled
    let mut link = node(7, Role::Link);
    link.semantic.label = "Docs".into();
    link.semantic.focusable = true;
    let enabled_link = project_dom_node_with_options(&link, options);
    assert_eq!(enabled_link.tag, "a");
    assert_eq!(enabled_link.attribute("href"), Some("#"));
    assert_eq!(enabled_link.attribute("role"), None);
    assert_eq!(enabled_link.attribute("tabindex"), Some("0"));

    link.semantic.disabled = true;
    let disabled_link = project_dom_node_with_options(&link, options);
    assert_eq!(disabled_link.attribute("href"), None);
    assert_eq!(disabled_link.attribute("role"), Some("link"));
    assert_eq!(disabled_link.attribute("tabindex"), Some("-1"));

    // Decorative image omits role="img" and sets aria-hidden="true" in native mode
    let image = node(8, Role::Image);
    let image_spec = project_dom_node_with_options(&image, options);
    assert_eq!(image_spec.attribute("role"), None);
    assert_eq!(image_spec.attribute("aria-hidden"), Some("true"));

    // Live region suppresses aria-live when emit_aria_live is false
    let mut status = node(9, Role::Text);
    status.semantic.live = Some(LiveRegion::Assertive);
    let status_spec = project_dom_node_with_options(&status, options);
    assert_eq!(status_spec.attribute("aria-live"), None);
    assert!(status_spec
        .attribute_updates()
        .any(|(name, value)| name == "aria-live" && value.is_none()));

    // Every attribute emitted in native mode is tracked in MANAGED_ATTRIBUTES
    for spec in [
        &spec,
        &heading_spec,
        &switch_spec,
        &radio_spec,
        &slider_spec,
        &pw_spec,
        &enabled_link,
        &disabled_link,
        &image_spec,
        &status_spec,
    ] {
        for (name, _) in &spec.attributes {
            assert!(
                MANAGED_ATTRIBUTES.contains(name),
                "native attribute {name} missing from MANAGED_ATTRIBUTES"
            );
        }
    }
}

#[test]
fn updating_an_element_touches_only_the_attributes_that_changed() {
    let mut control = node(9, Role::Button);
    control.semantic.focusable = true;
    control.semantic.label = "Save".to_owned();
    control.semantic.expanded = Some(false);
    let options = DomProjectionOptions::web_mirror(true);
    let before = project_dom_node_with_options(&control, options);
    control.semantic.label = "Saved".to_owned();
    control.semantic.expanded = None;
    let after = project_dom_node_with_options(&control, options);
    assert_eq!(
        after.changes_from(Some(&before)).collect::<Vec<_>>(),
        vec![("aria-label", Some("Saved")), ("aria-expanded", None)]
    );
    assert_eq!(after.changes_from(Some(&after)).count(), 0);
    assert_eq!(after.changes_from(None).count(), after.attributes.len());
}

#[test]
fn an_empty_multiline_field_keeps_its_control_through_typing_and_clearing() {
    let mut field = node(2, Role::TextArea);
    field.semantic.focusable = true;
    let options = DomProjectionOptions::web_mirror(true);
    for value in ["", "first", "first\nsecond", ""] {
        field.semantic.value_text = Some(value.to_owned());
        let projected = project_dom_node_with_options(&field, options);
        assert_eq!(projected.tag, "textarea");
        assert_eq!(projected.input_value.as_deref(), Some(value));
        assert_eq!(projected.attribute("type"), None);
    }
}
