use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NodeId, Size};
use aqua_reactive::Runtime;
use aqua_ui::binding::View;
use aqua_ui::element::{Button, Container};
use aqua_ui::events::dispatch_input;
use aqua_ui::input::{EventPhase, InputKind, InputResponse, Shortcut};
use aqua_ui::layout::NaiveMeasurer;
use aqua_ui::style::{px, Axis, LayoutStyle, Length, Style};
use aqua_ui::tree::{
    hash_key, ActionEvent, ActionKind, BoxContent, CanvasContent, NodeKind, NodeSpec, UiTree,
};

fn box_spec(key: Option<u64>) -> NodeSpec {
    let mut spec = NodeSpec::new(
        NodeKind::Box(BoxContent::default()),
        LayoutStyle {
            width: aqua_ui::style::Extent::Length(Length::Px(100.0)),
            height: aqua_ui::style::Extent::Length(Length::Px(24.0)),
            ..Default::default()
        },
    );
    spec.key = key.map(hash_key);
    spec
}

#[test]
fn custom_action_callbacks_survive_sibling_removal_and_drop_with_owner() {
    let mut tree = UiTree::new();
    let root = tree.mount_spec(
        box_spec(None)
            .child(box_spec(Some(1)))
            .child(box_spec(Some(2))),
    );
    let children = tree.get(root).unwrap().children.clone();
    let first = children[0];
    let second = children[1];

    let hits = Rc::new(RefCell::new(Vec::new()));
    for (node, custom_id) in [(first, 101u64), (first, 102u64), (second, 201u64)] {
        let hits = hits.clone();
        assert!(tree.set_action_callback(
            node,
            ActionKind::Custom(custom_id),
            Box::new(move |event| hits.borrow_mut().push((event.node, event.kind))),
        ));
    }

    assert!(tree.has_action(first, ActionKind::Custom(101)));
    assert!(tree.has_action(first, ActionKind::Custom(102)));
    assert!(tree.has_action(second, ActionKind::Custom(201)));

    // Replace callback for Custom(101) on `first`.
    let replaced_hits = Rc::new(Cell::new(0usize));
    let replaced_hits_cb = replaced_hits.clone();
    assert!(tree.set_action_callback(
        first,
        ActionKind::Custom(101),
        Box::new(move |_| replaced_hits_cb.set(replaced_hits_cb.get() + 1)),
    ));

    tree.fire_action(ActionEvent {
        node: first,
        kind: ActionKind::Custom(101),
        text: None,
        focused: None,
        source: None,
        request: None,
    });
    assert_eq!(replaced_hits.get(), 1);
    assert!(hits.borrow().is_empty());

    // Remove `first`; `second`'s actions must remain intact.
    assert!(tree.remove(first));
    assert!(!tree.has_action(first, ActionKind::Custom(101)));
    assert!(!tree.has_action(first, ActionKind::Custom(102)));
    assert!(tree.has_action(second, ActionKind::Custom(201)));

    tree.fire_action(ActionEvent {
        node: second,
        kind: ActionKind::Custom(201),
        text: None,
        focused: None,
        source: None,
        request: None,
    });
    assert_eq!(*hits.borrow(), vec![(second, ActionKind::Custom(201))]);
}

#[test]
fn shared_canvas_painter_refcounts_across_mount_update_and_removal() {
    let mut tree = UiTree::new();
    let root = tree.mount_spec(box_spec(None).child(NodeSpec::new(
        NodeKind::Canvas(CanvasContent::default()),
        LayoutStyle {
            width: aqua_ui::style::Extent::Length(Length::Px(40.0)),
            height: aqua_ui::style::Extent::Length(Length::Px(40.0)),
            ..Default::default()
        },
    )));
    let first = tree.get(root).unwrap().children[0];
    let paint_calls = Rc::new(Cell::new(0usize));
    let paint_calls_cb = paint_calls.clone();
    let pid = tree
        .set_canvas_painter(
            first,
            Box::new(move |_| {
                paint_calls_cb.set(paint_calls_cb.get() + 1);
                Vec::new()
            }),
        )
        .expect("canvas painter registered");
    assert_eq!(tree.footprint().canvas_painters, 1);

    // Mount a second canvas node sharing the same public painter id.
    let second = tree
        .insert_spec(
            root,
            1,
            NodeSpec::new(
                NodeKind::Canvas(CanvasContent { painter: Some(pid) }),
                LayoutStyle {
                    width: aqua_ui::style::Extent::Length(Length::Px(40.0)),
                    height: aqua_ui::style::Extent::Length(Length::Px(40.0)),
                    ..Default::default()
                },
            ),
        )
        .expect("second canvas inserted");
    assert_eq!(tree.footprint().canvas_painters, 1);

    // Removing the first node must keep the shared painter alive for the second.
    assert!(tree.remove(first));
    assert_eq!(tree.footprint().canvas_painters, 1);

    tree.compute_layout(Size::new(200.0, 200.0), &NaiveMeasurer)
        .unwrap();
    tree.emit_scene();
    assert_eq!(paint_calls.get(), 1);

    // Replacing the painter in place preserves its refcount while updating callback.
    let replaced_calls = Rc::new(Cell::new(0usize));
    let replaced_calls_cb = replaced_calls.clone();
    let pid_after = tree
        .set_canvas_painter(
            second,
            Box::new(move |_| {
                replaced_calls_cb.set(replaced_calls_cb.get() + 1);
                Vec::new()
            }),
        )
        .expect("canvas painter replaced");
    assert_eq!(pid_after, pid);
    assert_eq!(tree.footprint().canvas_painters, 1);

    tree.emit_scene();
    assert_eq!(paint_calls.get(), 1);
    assert_eq!(replaced_calls.get(), 1);

    // Updating the last referencing canvas to `painter: None` drops the painter immediately.
    let mut cleared = NodeSpec::new(
        NodeKind::Canvas(CanvasContent { painter: None }),
        LayoutStyle {
            width: aqua_ui::style::Extent::Length(Length::Px(40.0)),
            height: aqua_ui::style::Extent::Length(Length::Px(40.0)),
            ..Default::default()
        },
    );
    cleared.key = None;
    tree.sync_children(root, vec![cleared]);
    assert_eq!(tree.footprint().canvas_painters, 0);
}

#[test]
fn batch_eviction_preserves_focus_fallback_and_press_captures() {
    let mut tree = UiTree::new();
    let root = tree.mount_spec(
        box_spec(None)
            .child(box_spec(Some(1)).child(box_spec(Some(11))))
            .child(box_spec(Some(2)))
            .child(box_spec(Some(3))),
    );
    let children = tree.get(root).unwrap().children.clone();
    let row1 = children[0];
    let leaf11 = tree.get(row1).unwrap().children[0];
    let row2 = children[1];
    let row3 = children[2];

    assert!(tree.set_focusable(leaf11, true));
    assert!(tree.set_focused(Some(leaf11)));
    assert_eq!(tree.focused(), Some(leaf11));

    // Arm press captures on an evicted node and a surviving node.
    tree.arm_press(1, row1);
    tree.arm_press(2, row3);

    // Batch-evict row1 and row2 while keeping row3.
    let kept = tree.sync_children(root, vec![box_spec(Some(3))]);
    assert_eq!(kept, vec![row3]);
    assert!(tree.get(row1).is_none());
    assert!(tree.get(leaf11).is_none());
    assert!(tree.get(row2).is_none());
    assert!(tree.get(row3).is_some());

    // Focus falls back to parent once.
    assert_eq!(tree.focused(), Some(root));
    // Press capture on evicted row1 is cleared, while row3's capture remains.
    assert_eq!(tree.take_press(1), None);
    assert_eq!(tree.take_press(2), Some(row3));
}

#[test]
fn accelerators_preserve_lifo_order_and_clean_up_on_remove() {
    let runtime = Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());

    let log = Rc::new(RefCell::new(Vec::new()));
    let make_btn = |key: &'static str, label: &'static str, log: Rc<RefCell<Vec<&'static str>>>| {
        Button::new(label)
            .style(Style::new().width(px(80.0)).height(px(30.0)))
            .shortcut(Shortcut {
                key: Key::Char('k'),
                modifiers: Modifiers::CONTROL,
                action: ActionKind::Activate,
                repeat: false,
            })
            .on_activate(move || log.borrow_mut().push(label))
            .build()
            .with_key(key)
    };

    let content = Container::new()
        .style(
            Style::new()
                .width(px(200.0))
                .height(px(200.0))
                .axis(Axis::Column),
        )
        .child(make_btn("first", "first", log.clone()))
        .child(make_btn("second", "second", log.clone()))
        .build();
    let root = view.set_content(&mut tree, vec![content]).unwrap()[0];
    let children = tree.get(root).unwrap().children.clone();
    let first = children[0];
    let second = children[1];
    tree.compute_layout(Size::new(200.0, 200.0), &NaiveMeasurer)
        .unwrap();
    tree.set_focusable(root, true);
    tree.set_focused(Some(root));

    let key_event = InputEvent::KeyDown(KeyEvent {
        key: Key::Char('k'),
        modifiers: Modifiers::CONTROL,
        repeat: false,
    });

    // Most recently registered accelerator (`second`) fires first (LIFO).
    assert!(dispatch_input(&mut tree, &key_event));
    assert_eq!(*log.borrow(), vec!["second"]);

    // Remove `second`; `first` should now handle the accelerator.
    assert!(tree.remove(second));
    assert!(tree.get(first).is_some());
    assert!(dispatch_input(&mut tree, &key_event));
    assert_eq!(*log.borrow(), vec!["second", "first"]);
}

fn build_row_specs(range: std::ops::Range<u64>) -> Vec<NodeSpec> {
    range
        .map(|i| {
            box_spec(Some(i))
                .child(box_spec(Some(i * 10 + 1)))
                .child(box_spec(Some(i * 10 + 2)))
        })
        .collect()
}

fn attach_row_callbacks(tree: &mut UiTree, rows: &[NodeId]) {
    for &row in rows {
        tree.set_action_callback(row, ActionKind::Activate, Box::new(|_| {}));
        tree.listen_input(
            row,
            InputKind::PointerDown,
            EventPhase::Bubble,
            Rc::new(|_| InputResponse::default()),
        );
    }
}

#[test]
fn sync_children_800_row_replacement_with_canvas_and_actions_correctness() {
    let mut tree = UiTree::new();
    let root = tree.mount_spec(
        box_spec(None)
            .child(NodeSpec::new(
                NodeKind::Canvas(CanvasContent::default()),
                LayoutStyle {
                    width: aqua_ui::style::Extent::Length(Length::Px(100.0)),
                    height: aqua_ui::style::Extent::Length(Length::Px(40.0)),
                    ..Default::default()
                },
            ))
            .child(box_spec(Some(0))),
    );
    let root_children = tree.get(root).unwrap().children.clone();
    let canvas = root_children[0];
    let list = root_children[1];
    tree.set_canvas_painter(canvas, Box::new(|_| Vec::new()))
        .expect("canvas painter registered");

    let initial = tree.sync_children(list, build_row_specs(0..800));
    attach_row_callbacks(&mut tree, &initial);
    assert_eq!(initial.len(), 800);
    assert_eq!(tree.footprint().canvas_painters, 1);

    // Replace all 800 rows with 800 new rows.
    let next = tree.sync_children(list, build_row_specs(800..1600));
    assert_eq!(next.len(), 800);
    assert_eq!(tree.footprint().canvas_painters, 1);
    for old_id in initial {
        assert!(tree.get(old_id).is_none());
        assert!(!tree.has_action(old_id, ActionKind::Activate));
    }
    assert_eq!(tree.get(list).unwrap().children.len(), 800);
}

fn median(samples: &mut [f64]) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

#[test]
#[ignore]
fn eviction_scaling_report() {
    // 1) Full 800-row replacement: baseline (no actions/canvas) vs full (actions + listeners + canvas)
    let mut baseline_ms = Vec::new();
    let mut full_ms = Vec::new();
    for with_registries in [false, true] {
        let mut tree = UiTree::new();
        let root = tree.mount_spec(
            box_spec(None)
                .child(NodeSpec::new(
                    NodeKind::Canvas(CanvasContent::default()),
                    LayoutStyle {
                        width: aqua_ui::style::Extent::Length(Length::Px(100.0)),
                        height: aqua_ui::style::Extent::Length(Length::Px(40.0)),
                        ..Default::default()
                    },
                ))
                .child(box_spec(Some(0))),
        );
        let root_children = tree.get(root).unwrap().children.clone();
        let canvas = root_children[0];
        let list = root_children[1];
        if with_registries {
            tree.set_canvas_painter(canvas, Box::new(|_| Vec::new()));
        }
        let mut epoch = 0u64;
        let rows = tree.sync_children(list, build_row_specs(0..800));
        if with_registries {
            attach_row_callbacks(&mut tree, &rows);
        }
        for _ in 0..15 {
            epoch += 1;
            let start_key = epoch * 1000;
            let specs = build_row_specs(start_key..start_key + 800);
            let started = Instant::now();
            let next_rows = tree.sync_children(list, specs);
            let elapsed_ms = started.elapsed().as_secs_f64() * 1e3;
            if with_registries {
                full_ms.push(elapsed_ms);
                attach_row_callbacks(&mut tree, &next_rows);
            } else {
                baseline_ms.push(elapsed_ms);
            }
        }
    }
    println!(
        "800-row replacement: baseline_median={:.2}ms full_median={:.2}ms",
        median(&mut baseline_ms),
        median(&mut full_ms),
    );

    // 2) Fixed 50-row scroll eviction as unrelated tree size grows from ~1,002 to ~8,002 nodes
    for bg_rows in [300u64, 634, 1300, 2634] {
        let mut tree = UiTree::new();
        let root = tree.mount_spec(
            box_spec(None)
                .child(NodeSpec::new(
                    NodeKind::Canvas(CanvasContent::default()),
                    LayoutStyle {
                        width: aqua_ui::style::Extent::Length(Length::Px(100.0)),
                        height: aqua_ui::style::Extent::Length(Length::Px(40.0)),
                        ..Default::default()
                    },
                ))
                .child(box_spec(Some(0)))
                .child(box_spec(Some(1))),
        );
        let root_children = tree.get(root).unwrap().children.clone();
        let canvas = root_children[0];
        let background = root_children[1];
        let list = root_children[2];
        tree.set_canvas_painter(canvas, Box::new(|_| Vec::new()));

        let bg_ids = tree.sync_children(background, build_row_specs(100_000..100_000 + bg_rows));
        attach_row_callbacks(&mut tree, &bg_ids);

        let window = 50u64;
        let mut head = 0u64;
        let initial = tree.sync_children(list, build_row_specs(head..head + window));
        attach_row_callbacks(&mut tree, &initial);
        let total_nodes = tree.traverse().len();

        let mut samples_us = Vec::new();
        for _ in 0..25 {
            head += 50;
            let specs = build_row_specs(head..head + window);
            let started = Instant::now();
            let next = tree.sync_children(list, specs);
            let elapsed_us = started.elapsed().as_secs_f64() * 1e6;
            samples_us.push(elapsed_us);
            attach_row_callbacks(&mut tree, &next);
        }
        println!(
            "50-row scroll eviction: total_nodes={total_nodes} median={:.0}us",
            median(&mut samples_us),
        );
    }
}
