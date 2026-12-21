use accesskit::{Action, ActionData, NodeId as AkNodeId, TextPosition, TextSelection, TreeId};
use aqua_a11y::{pack_node_id, A11yBridge, A11yTree, BridgeActivationHandler, Connection};
use aqua_core::{NodeId, RawId, Rect, Role, SemanticNode};
use aqua_protocol::{
    A11yActionData, A11yNode, A11yRunContent, A11yText, A11yTextRun, AccessTreeUpdate,
};

fn owner(generation: u32) -> NodeId {
    NodeId::from_raw(RawId {
        index: 7,
        generation,
    })
}

fn text_node(generation: u32) -> A11yNode {
    let owner = owner(generation);
    A11yNode {
        semantic: SemanticNode::new(owner, Role::TextField),
        bounds: Some(Rect {
            x: 10.0,
            y: 20.0,
            w: 100.0,
            h: 20.0,
        }),
        scroll: aqua_core::Point::ZERO,
        children: vec![],
        text: Some(A11yText {
            selection_enabled: true,
            links: vec![],
            selection: Some((1, 14)),
            runs: vec![A11yTextRun {
                bounds: Rect {
                    x: 10.0,
                    y: 20.0,
                    w: 60.0,
                    h: 20.0,
                },
                content: A11yRunContent {
                    text: "a👩‍💻é".into(),
                    byte_start: 0,
                    word_starts: vec![0],
                    character_lengths: vec![1, 11, 2],
                    character_positions: vec![0.0, 10.0, 40.0],
                    character_widths: vec![10.0, 30.0, 20.0],
                    rtl: false,
                }
                .into(),
            }],
        }),
    }
}

fn selection_request(owner: NodeId, run: AkNodeId) -> accesskit::ActionRequest {
    accesskit::ActionRequest {
        action: Action::SetTextSelection,
        target_tree: TreeId::ROOT,
        target_node: pack_node_id(owner),
        data: Some(ActionData::SetTextSelection(TextSelection {
            anchor: TextPosition {
                node: run,
                character_index: 1,
            },
            focus: TextPosition {
                node: run,
                character_index: 3,
            },
        })),
    }
}

#[test]
fn text_run_ids_are_stable_reserved_and_stale_generations_reject_actions() {
    let mut tree = A11yTree::default();
    let original = text_node(0);
    let first = tree.build(owner(0), owner(0), std::slice::from_ref(&original));
    let run = first.nodes[0].1.children()[0];
    assert_eq!(run.0 >> 32, u64::from(u32::MAX));
    assert_ne!(run, pack_node_id(owner(u32::MAX)));
    assert_eq!(first.nodes[1].1.value(), Some("a👩‍💻é"));
    let next = tree.build(owner(0), owner(0), &[original]);
    assert_eq!(next.nodes[0].1.children(), &[run]);
    let translated = tree.translate(&selection_request(owner(0), run)).unwrap();
    assert_eq!(
        translated.data,
        A11yActionData::TextByteSelection {
            anchor_node: owner(0),
            anchor_byte: 1,
            focus_node: owner(0),
            focus_byte: 14
        }
    );
    let replacement = tree.build(owner(1), owner(1), &[text_node(1)]);
    assert_ne!(replacement.nodes[0].1.children()[0], run);
    assert!(tree.translate(&selection_request(owner(0), run)).is_none());
}

#[test]
fn bridge_stays_dormant_until_a_client_activates_then_wakes_for_every_inbound_event() {
    use accesskit::ActivationHandler;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let wakes = Arc::new(AtomicUsize::new(0));
    let count = wakes.clone();
    let bridge = A11yBridge::new(Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
    }));
    let update = AccessTreeUpdate {
        root: owner(0),
        focus: owner(0),
        nodes: vec![text_node(0)],
    };
    assert_eq!(bridge.connection(), Connection::Dormant);
    assert!(bridge.snapshot(&update).is_none());
    assert_eq!(wakes.load(Ordering::SeqCst), 0);

    let mut activation = BridgeActivationHandler::new(bridge.clone());
    let snapshot = activation.request_initial_tree().unwrap();
    assert_eq!(bridge.connection(), Connection::Connected);
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    assert!(bridge.snapshot(&update).is_none());
    bridge.native_action(&selection_request(
        owner(0),
        snapshot.nodes[0].1.children()[0],
    ));
    assert_eq!(wakes.load(Ordering::SeqCst), 2);
    let actions = bridge.drain_actions();
    assert_eq!(actions.len(), 1);
    assert!(matches!(
        actions[0].data,
        A11yActionData::TextByteSelection {
            anchor_byte: 1,
            focus_byte: 14,
            ..
        }
    ));
    assert!(bridge.drain_actions().is_empty());
}

#[test]
fn a_first_client_waits_for_the_runtime_and_gets_the_whole_tree_on_the_next_snapshot() {
    use accesskit::ActivationHandler;

    let bridge = A11yBridge::new(std::sync::Arc::new(|| {}));
    let update = AccessTreeUpdate {
        root: owner(0),
        focus: owner(0),
        nodes: vec![text_node(0)],
    };
    let mut activation = BridgeActivationHandler::new(bridge.clone());
    assert!(activation.request_initial_tree().is_none());
    assert_eq!(bridge.connection(), Connection::Connected);
    let full = bridge.snapshot(&update).unwrap();
    assert_eq!(
        full.tree.map(|tree| tree.root),
        Some(pack_node_id(owner(0)))
    );
    assert!(full.nodes.len() > 1);
}

#[test]
fn a_returning_client_gets_the_last_tree_at_once_unless_it_changed_while_away() {
    use accesskit::{ActivationHandler, DeactivationHandler};
    use aqua_a11y::BridgeDeactivationHandler;

    let bridge = A11yBridge::new(std::sync::Arc::new(|| {}));
    let mut activation = BridgeActivationHandler::new(bridge.clone());
    let mut deactivation = BridgeDeactivationHandler::new(bridge.clone());
    let mut update = AccessTreeUpdate {
        root: owner(0),
        focus: owner(0),
        nodes: vec![text_node(0)],
    };
    assert!(activation.request_initial_tree().is_none());
    let full = bridge.snapshot(&update).unwrap();
    deactivation.deactivate_accessibility();

    let initial = activation.request_initial_tree().unwrap();
    assert_eq!(initial.nodes, full.nodes);
    assert_eq!(initial.focus, full.focus);
    assert!(bridge.snapshot(&update).is_none());

    deactivation.deactivate_accessibility();
    bridge.missed_change();
    assert!(activation.request_initial_tree().is_none());
    update.nodes[0].semantic.label = "Renamed while away".to_owned();
    let current = bridge.snapshot(&update).unwrap();
    let root = current
        .nodes
        .iter()
        .find(|(id, _)| *id == pack_node_id(owner(0)))
        .unwrap();
    assert_eq!(root.1.label(), Some("Renamed while away"));
}

#[test]
fn identical_snapshots_are_skipped_and_reactivation_sends_a_full_tree() {
    let bridge = A11yBridge::new(std::sync::Arc::new(|| {}));
    bridge.connect();
    let mut update = AccessTreeUpdate {
        root: owner(0),
        focus: owner(0),
        nodes: vec![text_node(0)],
    };
    assert!(bridge.snapshot(&update).is_some());
    assert!(bridge.snapshot(&update).is_none());
    update.nodes[0].text.as_mut().unwrap().selection = Some((1, 2));
    assert!(bridge.snapshot(&update).is_some());
    assert!(bridge.snapshot(&update).is_none());
    bridge.connect();
    assert!(bridge.snapshot(&update).is_some());
}

#[test]
fn a_departed_assistive_client_stops_snapshots_and_a_returning_one_gets_the_full_tree() {
    let bridge = A11yBridge::new(std::sync::Arc::new(|| {}));
    bridge.connect();
    let update = AccessTreeUpdate {
        root: owner(0),
        focus: owner(0),
        nodes: vec![text_node(0)],
    };
    let full = bridge.snapshot(&update).unwrap().nodes.len();
    assert!(bridge.snapshot(&update).is_none());
    bridge.deactivate();
    assert_eq!(bridge.connection(), Connection::Dormant);
    assert!(bridge.snapshot(&update).is_none());
    bridge.connect();
    assert_eq!(bridge.snapshot(&update).unwrap().nodes.len(), full);
}

#[test]
fn a_leaving_and_returning_client_wakes_once_each_after_the_lock_and_advances_the_epoch() {
    use accesskit::{ActivationHandler, DeactivationHandler};
    use aqua_a11y::BridgeDeactivationHandler;
    use std::sync::{Arc, Mutex, OnceLock, Weak};

    let observed = Arc::new(Mutex::new(Vec::new()));
    let target: Arc<OnceLock<Weak<A11yBridge>>> = Arc::new(OnceLock::new());
    let (seen, reader) = (observed.clone(), target.clone());
    let bridge = A11yBridge::new(Arc::new(move || {
        let bridge = reader.get().and_then(Weak::upgrade).unwrap();
        seen.lock()
            .unwrap()
            .push((bridge.connection(), bridge.epoch()));
    }));
    target.set(Arc::downgrade(&bridge)).unwrap();
    let mut activation = BridgeActivationHandler::new(bridge.clone());
    let mut deactivation = BridgeDeactivationHandler::new(bridge.clone());
    assert_eq!(bridge.epoch(), 0);

    activation.request_initial_tree();
    deactivation.deactivate_accessibility();
    activation.request_initial_tree();

    assert_eq!(
        *observed.lock().unwrap(),
        vec![
            (Connection::Connected, 1),
            (Connection::Dormant, 1),
            (Connection::Connected, 2),
        ]
    );
}

#[test]
fn changed_snapshots_only_publish_changed_nodes_and_keep_text_actions_live() {
    let bridge = A11yBridge::new(std::sync::Arc::new(|| {}));
    bridge.connect();
    let mut update = AccessTreeUpdate {
        root: owner(0),
        focus: owner(0),
        nodes: vec![text_node(0)],
    };
    let initial = bridge.snapshot(&update).unwrap();
    assert!(initial.nodes.len() > 1);
    let run = initial.nodes[0].1.children()[0];
    update.nodes[0].semantic.label = "Updated label".to_owned();
    let changed = bridge.snapshot(&update).unwrap();
    assert_eq!(changed.nodes.len(), 1);
    assert_eq!(changed.nodes[0].0, pack_node_id(owner(0)));
    bridge.native_action(&selection_request(owner(0), run));
    assert_eq!(bridge.drain_actions().len(), 1);
    bridge.connect();
    assert_eq!(
        bridge.snapshot(&update).unwrap().nodes.len(),
        initial.nodes.len()
    );
}

fn region() -> NodeId {
    NodeId::from_raw(RawId {
        index: 3,
        generation: 0,
    })
}

fn scrolled_list(offset: f32, moved: f32) -> AccessTreeUpdate {
    let mut row = text_node(0);
    let mut shift = |rect: &mut Rect| rect.y -= moved;
    row.bounds.iter_mut().for_each(&mut shift);
    row.text
        .iter_mut()
        .flat_map(|text| text.runs.iter_mut())
        .for_each(|run| shift(&mut run.bounds));
    AccessTreeUpdate {
        root: region(),
        focus: region(),
        nodes: vec![
            A11yNode {
                semantic: SemanticNode::new(region(), Role::ScrollRegion),
                bounds: Some(Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 200.0,
                    h: 100.0,
                }),
                scroll: aqua_core::Point::new(0.0, offset),
                children: vec![owner(0)],
                text: None,
            },
            row,
        ],
    }
}

fn published(bridge: &A11yBridge, update: &AccessTreeUpdate) -> Vec<AkNodeId> {
    bridge
        .snapshot(update)
        .map(|snapshot| snapshot.nodes.iter().map(|(id, _)| *id).collect())
        .unwrap_or_default()
}

#[test]
fn scrolling_republishes_only_the_scroll_region_and_keeps_window_bounds() {
    let bridge = A11yBridge::new(std::sync::Arc::new(|| {}));
    bridge.connect();
    assert!(bridge.snapshot(&scrolled_list(0.0, 0.0)).is_some());
    let scrolled = scrolled_list(30.0, 30.0);
    assert_eq!(published(&bridge, &scrolled), vec![pack_node_id(region())]);
    let root = aqua_a11y::inspect(&scrolled).unwrap();
    assert_eq!(root.bounds, Some([0.0, 0.0, 200.0, 100.0]));
    let row = &root.children[0];
    assert_eq!(row.bounds, Some([10.0, -10.0, 110.0, 10.0]));
    assert_eq!(row.children[0].bounds, Some([10.0, -10.0, 70.0, 10.0]));
}

#[test]
fn reanchoring_a_list_republishes_its_rows_but_not_their_contents() {
    let bridge = A11yBridge::new(std::sync::Arc::new(|| {}));
    bridge.connect();
    let initial = bridge.snapshot(&scrolled_list(30.0, 30.0)).unwrap();
    let run = initial.nodes[1].1.children()[0];
    let reanchored = scrolled_list(430.0, 30.0);
    let changed = published(&bridge, &reanchored);
    assert_eq!(
        changed,
        vec![pack_node_id(region()), pack_node_id(owner(0))]
    );
    assert!(!changed.contains(&run));
    let row = &aqua_a11y::inspect(&reanchored).unwrap().children[0];
    assert_eq!(row.bounds, Some([10.0, -10.0, 110.0, 10.0]));
}

fn plain(index: u32, role: Role) -> A11yNode {
    let id = NodeId::from_raw(RawId {
        index,
        generation: 1,
    });
    A11yNode {
        semantic: SemanticNode {
            bounds: Some(Rect {
                x: 0.0,
                y: 0.0,
                w: 50.0,
                h: 20.0,
            }),
            ..SemanticNode::new(id, role)
        },
        bounds: Some(Rect {
            x: 0.0,
            y: 0.0,
            w: 50.0,
            h: 20.0,
        }),
        scroll: aqua_core::Point::ZERO,
        children: vec![],
        text: None,
    }
}

#[test]
fn only_dividers_with_a_valid_range_offer_adjustment_actions() {
    let mut divider = plain(1, Role::Separator);
    let range = aqua_core::NumericRangeSemantics {
        min: 0.0,
        max: 100.0,
        value: 60.0,
        step: 2.0,
    };
    let mut tree = A11yTree::default();
    let invalid = aqua_core::NumericRangeSemantics {
        step: f64::NAN,
        ..range
    };
    let id = divider.semantic.node;
    for (numeric, value) in [
        (None, None),
        (Some(invalid), None),
        (Some(range), Some(60.0)),
    ] {
        divider.semantic.numeric_range = numeric;
        let update = tree.build(id, id, std::slice::from_ref(&divider));
        let node = &update.nodes[0].1;
        assert_eq!(node.numeric_value(), value);
        for action in [Action::Increment, Action::Decrement, Action::SetValue] {
            assert_eq!(node.supports_action(action), value.is_some());
        }
    }
}

#[test]
fn reply_regions_ranges_scrolling_and_active_options_reach_uia() {
    use accesskit::{Live, Role as AkRole};
    use aqua_core::{LiveRegion, NumericRangeSemantics, ScrollSemantics};
    let mut root = plain(1, Role::ScrollRegion);
    let mut reply = plain(2, Role::Text);
    let mut chart = plain(3, Role::Group);
    let mut progress = plain(4, Role::ProgressIndicator);
    let mut trigger = plain(5, Role::ComboBox);
    let option = plain(6, Role::Option);
    let link = plain(7, Role::Link);
    let mut dialog = plain(8, Role::Dialog);
    root.semantic.scroll = Some(ScrollSemantics {
        x: 0.0,
        y: 40.0,
        x_max: 0.0,
        y_max: 400.0,
    });
    reply.semantic.label = "Partial answer".into();
    reply.semantic.live = Some(LiveRegion::Polite);
    reply.semantic.busy = true;
    reply.semantic.language = Some("nb-NO".into());
    chart.semantic.focusable = true;
    progress.semantic.numeric_range = Some(NumericRangeSemantics {
        min: 0.0,
        max: 100.0,
        value: 30.0,
        step: 1.0,
    });
    trigger.semantic.focused = true;
    trigger.semantic.active_descendant = Some(option.semantic.node);
    dialog.semantic.modal = true;
    let items = [root, reply, chart, progress, trigger, option, link, dialog];
    let ids: Vec<NodeId> = items.iter().map(|item| item.semantic.node).collect();
    let mut items = items.to_vec();
    items[0].children = ids[1..].to_vec();
    let update = A11yTree::default().build(ids[0], ids[4], &items);
    let node = |id: NodeId| {
        &update
            .nodes
            .iter()
            .find(|(packed, _)| *packed == pack_node_id(id))
            .unwrap()
            .1
    };
    let region = node(ids[0]);
    assert_eq!(region.scroll_y(), Some(40.0));
    assert_eq!(region.scroll_y_max(), Some(400.0));
    assert!(region.supports_action(Action::ScrollDown));
    assert!(region.supports_action(Action::SetScrollOffset));
    let reply = node(ids[1]);
    assert_eq!(reply.live(), Some(Live::Polite));
    assert!(reply.is_busy());
    assert_eq!(reply.language(), Some("nb-NO"));
    assert!(reply.supports_action(Action::ScrollIntoView));
    assert!(node(ids[2]).supports_action(Action::Focus));
    assert_eq!(node(ids[3]).numeric_value(), Some(30.0));
    assert_eq!(node(ids[3]).max_numeric_value(), Some(100.0));
    assert!(!node(ids[3]).supports_action(Action::SetValue));
    assert_eq!(node(ids[4]).active_descendant(), Some(pack_node_id(ids[5])));
    assert_eq!(node(ids[6]).role(), AkRole::Link);
    assert!(node(ids[6]).supports_action(Action::Click));
    assert!(node(ids[7]).is_modal());
}

#[test]
fn inline_links_become_named_uia_links_that_press_their_owner() {
    use accesskit::Role as AkRole;
    use aqua_protocol::A11yLink;
    let mut item = text_node(1);
    let owner = item.semantic.node;
    item.text.as_mut().unwrap().links = vec![
        A11yLink {
            label: "docs".into(),
            bounds: Rect {
                x: 10.0,
                y: 20.0,
                w: 30.0,
                h: 20.0,
            },
            focused: false,
        },
        A11yLink {
            label: "guide".into(),
            bounds: Rect {
                x: 50.0,
                y: 20.0,
                w: 30.0,
                h: 20.0,
            },
            focused: true,
        },
    ];
    let mut tree = A11yTree::default();
    let update = tree.build(owner, owner, &[item]);
    let links: Vec<_> = update
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == AkRole::Link)
        .collect();
    assert_eq!(
        links
            .iter()
            .map(|(_, node)| node.label())
            .collect::<Vec<_>>(),
        vec![Some("docs"), Some("guide")]
    );
    assert_eq!(update.focus, links[1].0);
    let pressed = tree
        .translate(&accesskit::ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: links[1].0,
            data: None,
        })
        .unwrap();
    assert_eq!(pressed.node, owner);
    assert_eq!(pressed.data, A11yActionData::Custom(1));
}

fn numbered_text_node(index: u32, text: &str, y: f32) -> A11yNode {
    let id = NodeId::from_raw(RawId {
        index,
        generation: 1,
    });
    let len = text.len();
    A11yNode {
        semantic: SemanticNode::new(id, Role::TextField),
        bounds: Some(Rect {
            x: 10.0,
            y,
            w: 200.0,
            h: 20.0,
        }),
        scroll: aqua_core::Point::ZERO,
        children: vec![],
        text: Some(A11yText {
            selection_enabled: true,
            links: vec![],
            selection: Some((0, len)),
            runs: vec![A11yTextRun {
                bounds: Rect {
                    x: 10.0,
                    y,
                    w: 180.0,
                    h: 20.0,
                },
                content: A11yRunContent {
                    text: text.into(),
                    byte_start: 0,
                    word_starts: vec![0],
                    character_lengths: vec![1; len],
                    character_positions: (0..len).map(|i| i as f32 * 8.0).collect(),
                    character_widths: vec![8.0; len],
                    rtl: false,
                }
                .into(),
            }],
        }),
    }
}

#[test]
fn single_node_text_edit_publishes_only_edited_owner_and_run() {
    let bridge = A11yBridge::new(std::sync::Arc::new(|| {}));
    bridge.connect();
    let mut root = plain(1, Role::Group);
    let n0 = numbered_text_node(2, "alpha", 10.0);
    let n1 = numbered_text_node(3, "bravo", 40.0);
    let n2 = numbered_text_node(4, "charlie", 70.0);
    root.children = vec![n0.semantic.node, n1.semantic.node, n2.semantic.node];
    let mut update = AccessTreeUpdate {
        root: root.semantic.node,
        focus: n1.semantic.node,
        nodes: vec![root, n0, n1, n2],
    };

    let initial = bridge.snapshot(&update).unwrap();
    assert_eq!(initial.nodes.len(), 7);
    let n0_run = initial.nodes[1].1.children()[0];
    let n1_run = initial.nodes[2].1.children()[0];

    let edited = &mut update.nodes[2];
    edited.semantic.label = "edited".into();
    let edited_text = edited.text.as_mut().unwrap();
    edited_text.selection = Some((0, 6));
    let run = std::sync::Arc::make_mut(&mut edited_text.runs[0].content);
    run.text = "edited".into();
    run.character_lengths = vec![1; 6];
    run.character_positions = (0..6).map(|i| i as f32 * 8.0).collect();
    run.character_widths = vec![8.0; 6];

    let diff = bridge.snapshot(&update).unwrap();
    let published_ids: Vec<_> = diff.nodes.iter().map(|(id, _)| *id).collect();
    assert_eq!(
        published_ids,
        vec![pack_node_id(update.nodes[2].semantic.node), n1_run]
    );
    assert_eq!(diff.nodes[0].1.label(), Some("edited"));
    assert_eq!(diff.nodes[0].1.children(), &[n1_run]);
    assert_eq!(diff.nodes[1].1.value(), Some("edited"));

    bridge.native_action(&selection_request(update.nodes[1].semantic.node, n0_run));
    bridge.native_action(&selection_request(update.nodes[2].semantic.node, n1_run));
    let actions = bridge.drain_actions();
    assert_eq!(actions.len(), 2);
    assert_eq!(actions[0].node, update.nodes[1].semantic.node);
    assert_eq!(actions[1].node, update.nodes[2].semantic.node);
}

#[test]
fn scroll_and_reanchor_propagate_parent_origins_only_to_affected_children() {
    let bridge = A11yBridge::new(std::sync::Arc::new(|| {}));
    bridge.connect();

    let build_scene = |offset: f32, moved: f32| {
        let mut root = plain(1, Role::Group);
        let mut scroll = plain(2, Role::ScrollRegion);
        scroll.bounds = Some(Rect {
            x: 0.0,
            y: 0.0,
            w: 200.0,
            h: 100.0,
        });
        scroll.scroll = aqua_core::Point::new(0.0, offset);
        let row_a = numbered_text_node(3, "row-a", 10.0 - moved);
        let row_b = numbered_text_node(4, "row-b", 40.0 - moved);
        let outside = numbered_text_node(5, "outside", 120.0);
        scroll.children = vec![row_a.semantic.node, row_b.semantic.node];
        root.children = vec![scroll.semantic.node, outside.semantic.node];
        AccessTreeUpdate {
            root: root.semantic.node,
            focus: root.semantic.node,
            nodes: vec![root, scroll, row_a, row_b, outside],
        }
    };

    let initial_update = build_scene(0.0, 0.0);
    let initial = bridge.snapshot(&initial_update).unwrap();
    let row_a_run = initial.nodes[2].1.children()[0];
    let row_b_run = initial.nodes[3].1.children()[0];

    let scrolled = build_scene(40.0, 40.0);
    assert_eq!(
        published(&bridge, &scrolled),
        vec![pack_node_id(scrolled.nodes[1].semantic.node)]
    );

    let reanchored = build_scene(240.0, 40.0);
    let changed = published(&bridge, &reanchored);
    assert_eq!(
        changed,
        vec![
            pack_node_id(reanchored.nodes[1].semantic.node),
            pack_node_id(reanchored.nodes[2].semantic.node),
            pack_node_id(reanchored.nodes[3].semantic.node),
        ]
    );
    assert!(!changed.contains(&row_a_run));
    assert!(!changed.contains(&row_b_run));
    assert!(!changed.contains(&pack_node_id(reanchored.nodes[4].semantic.node)));
}

#[test]
fn focus_only_and_root_only_changes_return_updates_including_unchanged_inline_link_focus() {
    use aqua_protocol::A11yLink;

    let bridge = A11yBridge::new(std::sync::Arc::new(|| {}));
    bridge.connect();

    let mut root = plain(1, Role::Group);
    let button = plain(2, Role::Button);
    let mut linked = numbered_text_node(3, "see docs and guide", 30.0);
    linked.text.as_mut().unwrap().links = vec![
        A11yLink {
            label: "docs".into(),
            bounds: Rect {
                x: 10.0,
                y: 30.0,
                w: 30.0,
                h: 20.0,
            },
            focused: false,
        },
        A11yLink {
            label: "guide".into(),
            bounds: Rect {
                x: 50.0,
                y: 30.0,
                w: 40.0,
                h: 20.0,
            },
            focused: true,
        },
    ];
    root.children = vec![button.semantic.node, linked.semantic.node];
    let root_id = root.semantic.node;
    let button_id = button.semantic.node;
    let linked_id = linked.semantic.node;

    let mut update = AccessTreeUpdate {
        root: root_id,
        focus: button_id,
        nodes: vec![root, button, linked],
    };

    let initial = bridge.snapshot(&update).unwrap();
    assert_eq!(initial.focus, pack_node_id(button_id));
    let linked_children = initial.nodes[2].1.children();
    let focused_link_id = linked_children[2];

    // Focus moves to `linked` without modifying any A11yNode; inline link focus must resolve.
    update.focus = linked_id;
    let focus_to_link = bridge.snapshot(&update).unwrap();
    assert!(focus_to_link.nodes.is_empty());
    assert_eq!(focus_to_link.focus, focused_link_id);
    assert!(bridge.snapshot(&update).is_none());

    // Focus moves back to `button`.
    update.focus = button_id;
    let focus_to_button = bridge.snapshot(&update).unwrap();
    assert!(focus_to_button.nodes.is_empty());
    assert_eq!(focus_to_button.focus, pack_node_id(button_id));

    // Root-only metadata change.
    update.root = button_id;
    let root_change = bridge.snapshot(&update).unwrap();
    assert!(root_change.nodes.is_empty());
    assert_eq!(root_change.tree.unwrap().root, pack_node_id(button_id));
    assert!(bridge.snapshot(&update).is_none());
}

#[test]
fn removed_text_owners_reject_stale_run_and_link_actions() {
    use aqua_protocol::A11yLink;

    let bridge = A11yBridge::new(std::sync::Arc::new(|| {}));
    bridge.connect();

    let mut root = plain(1, Role::Group);
    let mut kept = numbered_text_node(2, "kept", 10.0);
    kept.text.as_mut().unwrap().links = vec![A11yLink {
        label: "kept-link".into(),
        bounds: Rect {
            x: 10.0,
            y: 10.0,
            w: 40.0,
            h: 20.0,
        },
        focused: false,
    }];
    let mut removed = numbered_text_node(3, "removed", 40.0);
    removed.text.as_mut().unwrap().links = vec![A11yLink {
        label: "removed-link".into(),
        bounds: Rect {
            x: 10.0,
            y: 40.0,
            w: 40.0,
            h: 20.0,
        },
        focused: false,
    }];
    let kept_id = kept.semantic.node;
    let removed_id = removed.semantic.node;
    root.children = vec![kept_id, removed_id];

    let mut update = AccessTreeUpdate {
        root: root.semantic.node,
        focus: root.semantic.node,
        nodes: vec![root, kept, removed],
    };

    let initial = bridge.snapshot(&update).unwrap();
    let kept_run = initial.nodes[1].1.children()[0];
    let kept_link = initial.nodes[1].1.children()[1];
    let removed_run = initial.nodes[2].1.children()[0];
    let removed_link = initial.nodes[2].1.children()[1];

    // Remove the second text owner.
    update.nodes[0].children.retain(|id| *id != removed_id);
    update.nodes.retain(|node| node.semantic.node != removed_id);

    let diff = bridge.snapshot(&update).unwrap();
    assert_eq!(
        diff.nodes.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        vec![pack_node_id(update.nodes[0].semantic.node)]
    );

    // Actions targeting the removed owner's text run or inline link must be rejected.
    bridge.native_action(&selection_request(removed_id, removed_run));
    bridge.native_action(&accesskit::ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: removed_link,
        data: None,
    });
    assert!(bridge.drain_actions().is_empty());

    // Actions targeting the surviving owner's text run and inline link still work.
    bridge.native_action(&selection_request(kept_id, kept_run));
    bridge.native_action(&accesskit::ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: kept_link,
        data: None,
    });
    let actions = bridge.drain_actions();
    assert_eq!(actions.len(), 2);
    assert_eq!(actions[0].node, kept_id);
    assert_eq!(actions[1].node, kept_id);
    assert_eq!(actions[1].data, A11yActionData::Custom(0));

    // Clearing text on the surviving owner also rejects its stale synthetic IDs.
    update.nodes[1].text = None;
    let cleared = bridge.snapshot(&update).unwrap();
    assert_eq!(
        cleared.nodes.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        vec![pack_node_id(kept_id)]
    );
    bridge.native_action(&selection_request(kept_id, kept_run));
    bridge.native_action(&accesskit::ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: kept_link,
        data: None,
    });
    assert!(bridge.drain_actions().is_empty());
}

#[test]
fn large_tree_build_and_incremental_snapshot_scale_and_match_full_build() {
    const COUNT: usize = 5_000;
    let mut root = plain(1, Role::ScrollRegion);
    let mut nodes = Vec::with_capacity(COUNT + 1);
    let mut children = Vec::with_capacity(COUNT);
    for i in 0..COUNT {
        children.push(NodeId::from_raw(RawId {
            index: (i + 2) as u32,
            generation: 1,
        }));
    }
    root.children = children;
    let root_id = root.semantic.node;
    nodes.push(root);
    for i in 0..COUNT {
        let label = format!("row-{i:05}");
        nodes.push(numbered_text_node((i + 2) as u32, &label, i as f32 * 20.0));
    }

    let mut update = AccessTreeUpdate {
        root: root_id,
        focus: root_id,
        nodes,
    };

    let mut tree = A11yTree::default();
    let built = tree.build(update.root, update.focus, &update.nodes);
    assert_eq!(built.nodes.len(), 1 + COUNT * 2);
    assert_eq!(built.nodes[2500].1.children().len(), 1);

    let bridge = A11yBridge::new(std::sync::Arc::new(|| {}));
    bridge.connect();
    let initial = bridge.snapshot(&update).unwrap();
    assert_eq!(initial.nodes.len(), 1 + COUNT * 2);
    let target_owner = update.nodes[2500].semantic.node;
    let target_run = initial.nodes[2500].1.children()[0];

    let edited = &mut update.nodes[2500];
    edited.semantic.label = "updated-row".into();
    let edited_text = edited.text.as_mut().unwrap();
    edited_text.selection = Some((0, 11));
    let run = std::sync::Arc::make_mut(&mut edited_text.runs[0].content);
    run.text = "updated-row".into();
    run.character_lengths = vec![1; 11];
    run.character_positions = (0..11).map(|i| i as f32 * 8.0).collect();
    run.character_widths = vec![8.0; 11];

    let incremental = bridge.snapshot(&update).unwrap();
    assert_eq!(incremental.nodes.len(), 2);
    assert_eq!(incremental.nodes[0].0, pack_node_id(target_owner));
    assert_eq!(incremental.nodes[0].1.label(), Some("updated-row"));
    assert_eq!(incremental.nodes[1].0, target_run);
    assert_eq!(incremental.nodes[1].1.value(), Some("updated-row"));
}

#[test]
fn checkbox_heading_and_listbox_semantics_map_to_accesskit() {
    use accesskit::{Role as AkRole, Toggled};

    let mut root = plain(1, Role::Group);
    let mut checked_box = plain(2, Role::Checkbox);
    checked_box.semantic.label = "Enable".into();
    checked_box.semantic.checked = Some(true);

    let mut unchecked_box = plain(3, Role::Checkbox);
    unchecked_box.semantic.label = "Disable".into();
    unchecked_box.semantic.checked = Some(false);

    let mut heading = plain(4, Role::Heading(2));
    heading.semantic.label = "Settings".into();
    heading.semantic.level = Some(2);

    let mut listbox = plain(5, Role::ListBox);
    let mut option = plain(6, Role::Option);
    option.semantic.label = "Alpha".into();
    option.semantic.selected = true;
    listbox.children = vec![option.semantic.node];
    listbox.semantic.active_descendant = Some(option.semantic.node);

    root.children = vec![
        checked_box.semantic.node,
        unchecked_box.semantic.node,
        heading.semantic.node,
        listbox.semantic.node,
    ];
    let items = [root, checked_box, unchecked_box, heading, listbox, option];
    let ids: Vec<NodeId> = items.iter().map(|item| item.semantic.node).collect();
    let update = A11yTree::default().build(ids[0], ids[1], &items);
    let node = |id: NodeId| {
        &update
            .nodes
            .iter()
            .find(|(packed, _)| *packed == pack_node_id(id))
            .unwrap()
            .1
    };

    assert_eq!(node(ids[1]).role(), AkRole::CheckBox);
    assert_eq!(node(ids[1]).toggled(), Some(Toggled::True));
    assert_eq!(node(ids[2]).role(), AkRole::CheckBox);
    assert_eq!(node(ids[2]).toggled(), Some(Toggled::False));
    assert_eq!(node(ids[3]).role(), AkRole::Heading);
    assert_eq!(node(ids[3]).level(), Some(1));
    assert_eq!(node(ids[4]).role(), AkRole::ListBox);
    assert_eq!(node(ids[4]).active_descendant(), Some(pack_node_id(ids[5])));
    assert_eq!(node(ids[5]).role(), AkRole::ListBoxOption);
    assert_eq!(node(ids[5]).is_selected(), Some(true));
}

#[test]
fn described_by_forwards_to_accesskit_on_open_and_clears_on_close() {
    let mut root = plain(1, Role::Group);
    let mut trigger = plain(2, Role::Button);
    let mut tooltip = plain(3, Role::Tooltip);
    let stale_id = NodeId::from_raw(RawId {
        index: 99,
        generation: 1,
    });
    trigger.semantic.label = "Save".into();
    tooltip.semantic.label = "Save document".into();
    trigger.semantic.described_by = vec![tooltip.semantic.node, stale_id];
    root.children = vec![trigger.semantic.node, tooltip.semantic.node];

    let mut tree = A11yTree::default();
    let open = tree.build(
        root.semantic.node,
        trigger.semantic.node,
        &[root.clone(), trigger.clone(), tooltip.clone()],
    );
    let ak_trigger = open
        .nodes
        .iter()
        .find(|(id, _)| *id == pack_node_id(trigger.semantic.node))
        .map(|(_, node)| node)
        .expect("trigger node in AccessKit update");
    assert_eq!(
        ak_trigger.described_by(),
        &[pack_node_id(tooltip.semantic.node)]
    );

    // Closing the tooltip clears described_by.
    trigger.semantic.described_by.clear();
    root.children = vec![trigger.semantic.node];
    let closed = tree.build(root.semantic.node, trigger.semantic.node, &[root, trigger]);
    let ak_trigger = closed
        .nodes
        .iter()
        .find(|(id, _)| {
            *id == pack_node_id(NodeId::from_raw(RawId {
                index: 2,
                generation: 1,
            }))
        })
        .map(|(_, node)| node)
        .expect("trigger node in closed AccessKit update");
    assert!(ak_trigger.described_by().is_empty());
}

#[test]
fn the_editing_focus_is_the_focused_text_field() {
    let bridge = A11yBridge::new(std::sync::Arc::new(|| {}));
    let mut root = plain(1, Role::Group);
    let field = plain(2, Role::TextField);
    let mut button = plain(3, Role::Button);
    button.semantic.focusable = true;
    root.children = vec![field.semantic.node, button.semantic.node];
    let mut update = AccessTreeUpdate {
        root: root.semantic.node,
        focus: field.semantic.node,
        nodes: vec![root, field, button],
    };
    assert_eq!(bridge.snapshot(&update), None);
    assert_eq!(bridge.editing_focus(), None);

    bridge.connect();
    bridge.snapshot(&update).unwrap();
    assert_eq!(
        bridge.editing_focus(),
        Some(pack_node_id(update.nodes[1].semantic.node))
    );

    update.focus = update.nodes[2].semantic.node;
    bridge.snapshot(&update).unwrap();
    assert_eq!(bridge.editing_focus(), None);

    for role in [Role::PasswordField, Role::TextArea] {
        update.nodes[1].semantic.role = role;
        update.focus = update.nodes[1].semantic.node;
        bridge.snapshot(&update).unwrap();
        assert_eq!(
            bridge.editing_focus(),
            Some(pack_node_id(update.nodes[1].semantic.node))
        );
        update.focus = update.nodes[2].semantic.node;
        bridge.snapshot(&update).unwrap();
    }
}

#[test]
fn escape_can_dismiss_a_modal_only_while_focus_is_inside_it_and_a_client_is_mirrored() {
    use accesskit::DeactivationHandler;
    use aqua_a11y::BridgeDeactivationHandler;

    let bridge = A11yBridge::new(std::sync::Arc::new(|| {}));
    let mut root = plain(1, Role::Group);
    let mut dialog = plain(2, Role::Dialog);
    let mut name = plain(3, Role::TextField);
    let outside = plain(4, Role::Button);
    name.semantic.focusable = true;
    dialog.children = vec![name.semantic.node];
    root.children = vec![dialog.semantic.node, outside.semantic.node];
    dialog.semantic.modal = true;
    let mut update = AccessTreeUpdate {
        root: root.semantic.node,
        focus: name.semantic.node,
        nodes: vec![root, dialog, name, outside],
    };
    assert_eq!(bridge.snapshot(&update), None);
    assert!(!bridge.focus_in_modal());

    bridge.connect();
    bridge.snapshot(&update).unwrap();
    assert!(bridge.focus_in_modal());

    update.focus = update.nodes[3].semantic.node;
    bridge.snapshot(&update).unwrap();
    assert!(!bridge.focus_in_modal());

    update.focus = update.nodes[1].semantic.node;
    bridge.snapshot(&update).unwrap();
    assert!(bridge.focus_in_modal());

    update.nodes[1].semantic.modal = false;
    bridge.snapshot(&update).unwrap();
    assert!(!bridge.focus_in_modal());

    update.nodes[1].semantic.modal = true;
    bridge.snapshot(&update).unwrap();
    BridgeDeactivationHandler::new(bridge.clone()).deactivate_accessibility();
    assert!(!bridge.focus_in_modal());
}
