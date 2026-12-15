use aqua_core::{DisplayItem, NodeId};
use aqua_runtime::Runtime;
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::ui::{Container, Text as UiText};
use aqua_ui::style::{px, Axis, Style};
use aqua_ui::tree::NodeKind;

fn transcript() -> (Runtime, Vec<NodeId>) {
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime.set_viewport(800.0, 600.0, 1.0);
    runtime
        .mount(|_| {
            Container::new()
                .style(Style::new().axis(Axis::Column))
                .children((0..1000).map(|index| {
                    UiText::builder()
                        .arg(format!(
                            "Message {index}: a streaming conversation with retained text."
                        ))
                        .style(Style::new().width(px(720.0)).height(px(24.0)))
                        .build()
                }))
                .child(
                    UiText::builder()
                        .arg("draft")
                        .editable(true)
                        .style(Style::new().width(px(720.0)).height(px(24.0)))
                        .build(),
                )
                .build()
        })
        .unwrap();
    runtime.build_frame().unwrap();
    let nodes = runtime
        .tree()
        .traverse()
        .into_iter()
        .filter(|node| matches!(runtime.tree().get(*node).unwrap().kind, NodeKind::Text(_)))
        .collect();
    (runtime, nodes)
}

fn items(runtime: &Runtime) -> Vec<DisplayItem> {
    runtime
        .scene()
        .ordered()
        .map(|(_, item)| item.clone())
        .collect()
}

#[test]
fn idle_transcript_frames_reuse_the_scene_without_inspecting_text() {
    let (mut runtime, _) = transcript();
    let expected = items(&runtime);
    for frame in 1..5 {
        runtime.advance_clock(frame as f64 / 60.0);
        runtime.build_frame().unwrap();
        let work = runtime.frame_work();
        assert!(runtime.frame_stats().layout_skipped);
        assert!(work.tree_scene_reused);
        assert_eq!(work.text_nodes_checked, 0);
        assert_eq!(work.text_source_bytes, 0);
        assert_eq!(work.text_runs_shaped, 0);
        assert_eq!(work.tree_scene_ops_emitted, 0);
        assert_eq!(work.scene_items_reconciled, 0);
        assert_eq!(items(&runtime), expected);
    }
}

#[test]
fn streaming_a_message_shapes_only_its_changed_source() {
    let (mut runtime, nodes) = transcript();
    let mut message = String::from("Streaming");
    for _ in 0..5 {
        message.push_str(" another token");
        runtime.tree_mut().set_text(nodes[999], message.clone());
        runtime.build_frame().unwrap();
        let work = runtime.frame_work();
        assert_eq!(work.text_nodes_checked, 1);
        assert_eq!(work.text_source_bytes, message.len());
        assert_eq!(work.text_runs_shaped, 1);
        assert!(!work.tree_scene_reused);
        assert_eq!(work.tree_scene_ops_emitted, 1);
    }
}

#[test]
fn moving_the_composer_caret_does_not_reshape_the_transcript() {
    let (mut runtime, nodes) = transcript();
    let composer = nodes[1000];
    runtime.tree_mut().set_focused(Some(composer));
    runtime.build_frame().unwrap();
    runtime
        .tree_mut()
        .set_text_selection(composer, Some(aqua_text::Selection::caret_at(2)));
    runtime.build_frame().unwrap();
    let work = runtime.frame_work();
    assert_eq!(work.text_source_bytes, 0);
    assert!(work.tree_scene_reused);
    assert!(runtime.frame_stats().layout_skipped);
    assert_eq!(work.text_runs_shaped, 0);
    runtime.build_frame().unwrap();
    assert!(runtime.frame_work().tree_scene_reused);
    assert_eq!(runtime.frame_work().text_nodes_checked, 0);
    assert!(runtime.frame_work().scene_items_reconciled < 10);
}

#[test]
fn viewport_and_scale_changes_invalidate_cached_geometry_and_runs() {
    let (mut runtime, _) = transcript();
    runtime.set_viewport(900.0, 600.0, 1.0);
    runtime.build_frame().unwrap();
    assert!(!runtime.frame_work().tree_scene_reused);
    runtime.set_viewport(900.0, 600.0, 2.0);
    runtime.build_frame().unwrap();
    assert!(!runtime.frame_work().tree_scene_reused);
    assert_eq!(runtime.frame_work().text_runs_shaped, 1001);
}

#[test]
fn changing_selection_preserves_base_scene_ids_and_paints_behind_glyphs() {
    let (mut runtime, nodes) = transcript();
    let composer = nodes[1000];
    runtime.tree_mut().set_focused(Some(composer));
    runtime.build_frame().unwrap();
    let text_ids: Vec<_> = runtime
        .scene()
        .ordered()
        .filter_map(|(id, item)| matches!(item, DisplayItem::Text { .. }).then_some(id))
        .collect();
    runtime.scene_mut().drain_changes();
    runtime
        .tree_mut()
        .set_text_selection(composer, Some(aqua_text::Selection::new(0, 3)));
    runtime.build_frame().unwrap();
    assert!(runtime.frame_work().tree_scene_reused);
    assert_eq!(runtime.frame_work().text_source_bytes, 0);
    let updated_text_ids: Vec<_> = runtime
        .scene()
        .ordered()
        .filter_map(|(id, item)| matches!(item, DisplayItem::Text { .. }).then_some(id))
        .collect();
    assert_eq!(text_ids, updated_text_ids);
    assert!(runtime.scene().pending_change_count() < 10);
    let scene = items(&runtime);
    let selection_index = scene
        .iter()
        .position(|item| matches!(item, DisplayItem::Rect { fill, .. } if fill.alpha == 0.35))
        .unwrap();
    let composer_index = scene
        .iter()
        .rposition(|item| matches!(item, DisplayItem::Text { .. }))
        .unwrap();
    assert!(selection_index < composer_index);
}

#[test]
fn loading_a_font_invalidates_idle_text_layout_and_run_revisions() {
    let fonts = SharedFonts::new();
    let bytes = {
        let mut manager = fonts.lock();
        let face = manager.first_face().unwrap();
        manager.export_face_data(face).unwrap()
    };
    let mut runtime = Runtime::new(fonts.clone(), SharedRuns::new());
    runtime
        .mount(|_| {
            UiText::builder()
                .arg("Font generation changes must reshape retained text")
                .multiline(true)
                .build()
        })
        .unwrap();
    runtime.set_viewport(300.0, 200.0, 1.0);
    runtime.build_frame().unwrap();
    let revision = runtime
        .scene()
        .ordered()
        .find_map(|(_, item)| match item {
            DisplayItem::Text { run, .. } => Some(run.revision),
            _ => None,
        })
        .unwrap();
    runtime.build_frame().unwrap();
    assert!(runtime.frame_work().tree_scene_reused);
    fonts.lock().load_font_bytes(bytes);
    runtime.build_frame().unwrap();
    assert!(!runtime.frame_stats().layout_skipped);
    assert!(!runtime.frame_work().tree_scene_reused);
    assert_eq!(runtime.frame_work().text_runs_shaped, 1);
    let updated = runtime
        .scene()
        .ordered()
        .find_map(|(_, item)| match item {
            DisplayItem::Text { run, .. } => Some(run.revision),
            _ => None,
        })
        .unwrap();
    assert!(updated > revision);
}

#[test]
fn animation_deadlines_and_reduced_motion_preserve_unchanged_tree_cache() {
    use aqua_ui::motion::{Easing, MotionKind, MotionValue};

    let (mut runtime, _) = transcript();
    let motion = runtime.host_mut().motion_mut();
    let handle = motion.spawn(
        None,
        MotionValue::Scalar(0.0),
        MotionKind::Tween {
            duration_secs: 1.0,
            easing: Easing::Linear,
        },
        0.0,
    );
    motion
        .set_target(handle, MotionValue::Scalar(1.0), 0.0)
        .unwrap();
    runtime.advance_clock(0.1);
    assert!(runtime.build_frame().unwrap().is_some());
    assert!(runtime.frame_work().tree_scene_reused);
    assert_eq!(runtime.frame_work().text_nodes_checked, 0);
    runtime.apply_startup_motion_policy(true);
    runtime.advance_clock(0.2);
    assert!(runtime.build_frame().unwrap().is_none());
    assert!(runtime.frame_work().tree_scene_reused);
    assert_eq!(runtime.frame_work().text_runs_shaped, 0);
}

#[test]
fn control_word_and_document_selection_reuse_the_entire_transcript_scene() {
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
    use aqua_text::Selection;
    use aqua_ui::tree::TextBacking;

    let (mut runtime, nodes) = transcript();
    let composer = nodes[1000];
    runtime.tree_mut().set_focused(Some(composer));
    runtime.build_frame().unwrap();
    let control_shift = Modifiers::CONTROL.union(Modifiers::SHIFT);
    let steps = [
        (
            Key::Named(NamedKey::Home),
            Modifiers::CONTROL,
            Selection::caret_at(0),
        ),
        (
            Key::Named(NamedKey::Right),
            Modifiers::CONTROL,
            Selection::caret_at(5),
        ),
        (
            Key::Named(NamedKey::Home),
            control_shift,
            Selection::new(5, 0),
        ),
        (Key::Char('a'), Modifiers::CONTROL, Selection::new(0, 5)),
        (
            Key::Named(NamedKey::End),
            Modifiers::CONTROL,
            Selection::caret_at(5),
        ),
        (
            Key::Named(NamedKey::Left),
            Modifiers::CONTROL,
            Selection::caret_at(0),
        ),
    ];
    for (key, modifiers, expected) in steps {
        assert!(runtime.handle_input(&InputEvent::KeyDown(KeyEvent {
            key,
            modifiers,
            repeat: false
        })));
        let NodeKind::Text(text) = &runtime.tree().get(composer).unwrap().kind else {
            panic!()
        };
        let TextBacking::Editable(editor) = &text.backing else {
            panic!()
        };
        assert_eq!(editor.selection(), expected);
        runtime.build_frame().unwrap();
        let work = runtime.frame_work();
        assert!(runtime.frame_stats().layout_skipped);
        assert!(work.tree_scene_reused);
        assert_eq!(work.text_nodes_checked, 0);
        assert_eq!(work.text_source_bytes, 0);
        assert_eq!(work.text_runs_shaped, 0);
        assert_eq!(work.tree_scene_ops_emitted, 0);
    }
}

#[test]
fn idle_highlighted_transcript_frames_skip_text_background_recomputation() {
    use aqua_core::ColorProfile;
    use aqua_text::StyledSpan;

    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new())
        .with_color_profile(ColorProfile::EncodedSrgb);
    runtime.set_viewport(800.0, 600.0, 1.0);
    runtime
        .mount(|_| {
            Container::new()
                .style(Style::new().axis(Axis::Column))
                .children((0..1000).map(|index| {
                    UiText::builder()
                        .spans(vec![
                            StyledSpan::plain(format!("Message {index}: ")),
                            StyledSpan::plain("highlighted token")
                                .background_paint([0.12, 0.72, 0.45, 0.55]),
                            StyledSpan::plain(" trailing text."),
                        ])
                        .style(Style::new().width(px(720.0)).height(px(24.0)))
                        .build()
                }))
                .build()
        })
        .unwrap();
    runtime.build_frame().unwrap();
    let expected = items(&runtime);
    let background_count = expected
        .iter()
        .filter(|item| matches!(item, DisplayItem::BackgroundPaint { .. }))
        .count();
    assert!(background_count >= 1000);
    for frame in 1..5 {
        runtime.advance_clock(frame as f64 / 60.0);
        runtime.build_frame().unwrap();
        let work = runtime.frame_work();
        assert!(runtime.frame_stats().layout_skipped);
        assert!(work.tree_scene_reused);
        assert_eq!(work.text_nodes_checked, 0);
        assert_eq!(work.text_source_bytes, 0);
        assert_eq!(work.text_runs_shaped, 0);
        assert_eq!(work.tree_scene_ops_emitted, 0);
        assert_eq!(work.scene_items_reconciled, 0);
        assert_eq!(items(&runtime), expected);
    }
}

#[test]
fn scrolling_highlighted_rows_skips_text_background_recomputation() {
    use aqua_core::{ColorProfile, Point};
    use aqua_text::StyledSpan;
    use aqua_ui::element::ui::Scroll;

    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new())
        .with_color_profile(ColorProfile::EncodedSrgb);
    runtime.set_viewport(800.0, 400.0, 1.0);
    runtime
        .mount(|_| {
            Scroll::new()
                .style(Style::new().width(px(800.0)).height(px(400.0)))
                .child(
                    Container::new()
                        .style(
                            Style::new()
                                .axis(Axis::Column)
                                .width(px(760.0))
                                .height(px(200.0 * 24.0))
                                .flex_shrink(0.0),
                        )
                        .children((0..200).map(|index| {
                            UiText::builder()
                                .spans(vec![
                                    StyledSpan::plain(format!("Row {index}: ")),
                                    StyledSpan::plain("highlighted")
                                        .background_paint([0.55, 0.70, 0.48, 0.50]),
                                ])
                                .style(
                                    Style::new()
                                        .width(px(720.0))
                                        .height(px(24.0))
                                        .flex_shrink(0.0),
                                )
                                .build()
                        }))
                        .build(),
                )
                .build()
        })
        .unwrap();
    runtime.build_frame().unwrap();
    let scroll = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| matches!(runtime.tree().get(*node).unwrap().kind, NodeKind::Scroll(_)))
        .unwrap();
    for step in 1..=3 {
        runtime
            .tree_mut()
            .scroll_to(scroll, Point::new(0.0, step as f32 * 24.0));
        runtime.build_frame().unwrap();
        let work = runtime.frame_work();
        assert!(work.tree_scene_reused);
        assert_eq!(work.text_nodes_checked, 0);
        assert_eq!(work.text_runs_shaped, 0);
        assert_eq!(work.scene_items_reconciled, 1);
    }
}

fn normalized_items(runtime: &Runtime) -> Vec<DisplayItem> {
    runtime
        .scene()
        .ordered()
        .map(|(_, item)| {
            let mut item = item.clone();
            if let DisplayItem::Text { run, .. } = &mut item {
                *run = aqua_core::TextRun { id: 0, revision: 0 };
            }
            item
        })
        .collect()
}

#[test]
fn cached_text_backgrounds_match_uncached_scene_across_mutations() {
    use aqua_core::{BackgroundPaint, ColorProfile, Hsla};
    use aqua_text::{Selection, StyledSpan};
    use aqua_ui::tree::HslTextAppearance;

    let solid_bg = [0.15, 0.75, 0.45, 0.6];
    let edited_bg = [0.42, 0.68, 0.52, 0.7];
    let sel_bg_a = BackgroundPaint::Solid(Hsla {
        h: 0.60,
        s: 0.80,
        l: 0.50,
        a: 0.35,
    });
    let sel_bg_b = BackgroundPaint::Solid(Hsla {
        h: 0.85,
        s: 0.70,
        l: 0.55,
        a: 0.45,
    });
    let appearance = HslTextAppearance {
        selection: sel_bg_a,
        caret: Hsla {
            h: 0.95,
            s: 0.80,
            l: 0.50,
            a: 1.0,
        },
        caret_width: 2.0,
        ime_underline: Hsla {
            h: 0.60,
            s: 0.80,
            l: 0.50,
            a: 0.8,
        },
        ime_underline_width: 1.0,
    };

    let build_scene = |spans0: Vec<StyledSpan>,
                       spans1: Vec<StyledSpan>,
                       selection_bg: Option<BackgroundPaint>,
                       focus_idx: Option<usize>,
                       selection: Option<(usize, Selection)>| {
        let mut rt = Runtime::new(SharedFonts::new(), SharedRuns::new())
            .with_color_profile(ColorProfile::EncodedSrgb);
        rt.set_viewport(400.0, 200.0, 1.0);
        rt.set_selection_background(selection_bg);
        rt.mount(move |_| {
            Container::new()
                .style(Style::new().axis(Axis::Column))
                .child(
                    UiText::builder()
                        .spans(spans0)
                        .editable(true)
                        .hsl_text_appearance(appearance)
                        .style(Style::new().width(px(80.0)).height(px(28.0)))
                        .build(),
                )
                .child(
                    UiText::builder()
                        .spans(spans1)
                        .editable(true)
                        .hsl_text_appearance(appearance)
                        .style(Style::new().width(px(360.0)).height(px(28.0)))
                        .build(),
                )
                .build()
        })
        .unwrap();
        let nodes: Vec<NodeId> = rt
            .tree()
            .traverse()
            .into_iter()
            .filter(|node| matches!(rt.tree().get(*node).unwrap().kind, NodeKind::Text(_)))
            .collect();
        if let Some(idx) = focus_idx {
            rt.tree_mut().set_focused(Some(nodes[idx]));
        }
        if let Some((idx, sel)) = selection {
            rt.tree_mut().set_text_selection(nodes[idx], Some(sel));
        }
        rt.build_frame().unwrap();
        (rt, nodes)
    };

    let spans0_initial = vec![
        StyledSpan::plain("alpha bravo charlie delta echo foxtrot golf").background_paint(solid_bg),
    ];
    let spans1_initial = vec![
        StyledSpan::plain("prefix "),
        StyledSpan::plain("selection-bg-span").selection_background(),
        StyledSpan::plain(" "),
        StyledSpan::plain("solid-bg-span").background_paint(solid_bg),
    ];

    let (mut runtime, nodes) = build_scene(
        spans0_initial.clone(),
        spans1_initial.clone(),
        Some(sel_bg_a),
        None,
        None,
    );

    // 1. Changing set_selection_background updates SpanBackground::Selection to match fresh scene
    runtime.set_selection_background(Some(sel_bg_b));
    runtime.build_frame().unwrap();
    let (fresh, _) = build_scene(
        spans0_initial.clone(),
        spans1_initial.clone(),
        Some(sel_bg_b),
        None,
        None,
    );
    assert_eq!(normalized_items(&runtime), normalized_items(&fresh));

    // 2. Editing a single highlighted text node shapes only that node and matches fresh scene
    let spans1_edited = vec![
        StyledSpan::plain("updated "),
        StyledSpan::plain("selection-bg-span").selection_background(),
        StyledSpan::plain(" "),
        StyledSpan::plain("new-highlight").background_paint(edited_bg),
    ];
    let spans1_edited_text: String = spans1_edited
        .iter()
        .map(|span| span.text.as_str())
        .collect();
    runtime
        .tree_mut()
        .edit_text(nodes[1], |text| {
            text.set_text(&spans1_edited_text);
            text.spans = spans1_edited.clone();
        })
        .unwrap();
    runtime.build_frame().unwrap();
    assert_eq!(runtime.frame_work().text_nodes_checked, 1);
    assert_eq!(runtime.frame_work().text_runs_shaped, 1);
    let (fresh, _) = build_scene(
        spans0_initial.clone(),
        spans1_edited.clone(),
        Some(sel_bg_b),
        None,
        None,
    );
    assert_eq!(normalized_items(&runtime), normalized_items(&fresh));

    // 3. Scrolling horizontally in an editable highlighted field matches fresh scene
    let end_byte = spans0_initial[0].text.len();
    runtime.tree_mut().set_focused(Some(nodes[0]));
    runtime
        .tree_mut()
        .set_text_selection(nodes[0], Some(Selection::caret_at(end_byte)));
    runtime.build_frame().unwrap();
    let (fresh, _) = build_scene(
        spans0_initial.clone(),
        spans1_edited.clone(),
        Some(sel_bg_b),
        Some(0),
        Some((0, Selection::caret_at(end_byte))),
    );
    assert_eq!(normalized_items(&runtime), normalized_items(&fresh));

    // 4. Dragging selection across a highlighted node (split -> resize -> clear) matches fresh scene
    let (mut drag_rt, drag_nodes) = build_scene(
        spans0_initial.clone(),
        spans1_edited.clone(),
        Some(sel_bg_b),
        Some(1),
        None,
    );
    for sel in [
        Some(Selection::new(4, 18)),
        Some(Selection::new(4, 30)),
        Some(Selection::caret_at(0)),
    ] {
        drag_rt.tree_mut().set_text_selection(drag_nodes[1], sel);
        drag_rt.build_frame().unwrap();
        let (fresh, _) = build_scene(
            spans0_initial.clone(),
            spans1_edited.clone(),
            Some(sel_bg_b),
            Some(1),
            sel.map(|s| (1, s)),
        );
        assert_eq!(normalized_items(&drag_rt), normalized_items(&fresh));
    }

    // 5. Non-encoded color profile error is preserved across repeated frames
    let mut bad = Runtime::new(SharedFonts::new(), SharedRuns::new());
    bad.set_viewport(200.0, 40.0, 1.0);
    bad.mount(|_| {
        UiText::builder()
            .spans(vec![
                StyledSpan::plain("invalid").background_paint([0.1, 0.2, 0.3, 1.0])
            ])
            .build()
    })
    .unwrap();
    assert!(bad.build_frame().is_err());
    assert!(bad.build_frame().is_err());
}

#[test]
fn zz_probe() {
    let (mut runtime, nodes) = transcript();
    runtime.advance_clock(1.0);
    runtime.build_frame().unwrap();
    eprintln!("idle {:?}", runtime.frame_work());
    runtime
        .tree_mut()
        .set_text(nodes[999], "changed".to_string());
    runtime.build_frame().unwrap();
    eprintln!("stream {:?}", runtime.frame_work());
    runtime.build_frame().unwrap();
    eprintln!("after {:?}", runtime.frame_work());
}
