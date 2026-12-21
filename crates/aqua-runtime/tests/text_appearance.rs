use aqua_core::{DisplayItem, ImeEvent, InputEvent, Oklch, PreeditClause, PreeditUnderline};
use aqua_runtime::Runtime;
use aqua_text::{Selection, SharedFonts, SharedRuns};
use aqua_ui::{
    element::ui::Text,
    style::{px, Style},
    tree::{NodeKind, TextAppearance, TextBacking},
};

#[test]
fn restyling_the_same_marked_text_replaces_only_the_clause_strokes() {
    let appearance = TextAppearance {
        selection: Oklch::from_hex("#ff0000").unwrap(),
        caret: Oklch::from_hex("#00ff00").unwrap(),
        caret_width: 1.0,
        ime_underline: Oklch::from_hex("#0000ff").unwrap(),
        ime_underline_width: 1.0,
    };
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime
        .mount(|_| {
            Text::new("a")
                .editable(true)
                .text_appearance(appearance)
                .style(Style::new().width(px(200.0)).height(px(40.0)))
                .build()
        })
        .unwrap();
    runtime.set_viewport(400.0, 100.0, 2.0);
    let node = runtime.tree().root().unwrap();
    runtime.tree_mut().set_focused(Some(node));
    runtime
        .tree_mut()
        .set_text_selection(node, Some(Selection::new(1, 1)));
    let mut render = |clauses| {
        runtime.handle_input(&InputEvent::Ime(ImeEvent::Update {
            marked: "abcd".into(),
            cursor: Some((2, 2)),
            clauses,
        }));
        runtime.build_frame().unwrap();
        runtime
            .scene()
            .ordered()
            .filter_map(|(_, item)| match item {
                DisplayItem::Rect { fill, bounds, .. } if *fill == appearance.ime_underline => {
                    Some(*bounds)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let plain = render(Vec::new());
    assert_eq!(plain.len(), 1);
    let styled = render(vec![
        PreeditClause {
            range: 0..2,
            underline: PreeditUnderline::Thick,
        },
        PreeditClause {
            range: 2..4,
            underline: PreeditUnderline::Dotted,
        },
    ]);
    assert!(styled.len() > 2);
    assert_eq!(styled[0].x, plain[0].x);
    assert_eq!(styled[0].h, 2.0 * plain[0].h);
    assert!(styled[0].right() < styled[1].x);
    assert!(styled[1..].iter().all(|dot| dot.h == 1.0 && dot.w <= 1.0));
    assert!(render(vec![PreeditClause {
        range: 0..4,
        underline: PreeditUnderline::None
    }])
    .is_empty());
}

#[test]
fn selection_caret_and_composition_use_text_appearance_in_logical_pixels() {
    let appearance = TextAppearance {
        selection: Oklch::from_hex("#ff0000").unwrap(),
        caret: Oklch::from_hex("#00ff00").unwrap(),
        caret_width: 2.0,
        ime_underline: Oklch::from_hex("#0000ff").unwrap(),
        ime_underline_width: 1.0,
    };
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime
        .mount(|_| {
            Text::builder()
                .arg("hello")
                .editable(true)
                .text_appearance(appearance)
                .style(Style::new().width(px(200.0)).height(px(40.0)))
                .build()
        })
        .unwrap();
    runtime.set_viewport(400.0, 100.0, 2.0);
    let node = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| matches!(runtime.tree().get(*node).unwrap().kind, NodeKind::Text(_)))
        .unwrap();
    runtime.tree_mut().set_focused(Some(node));
    runtime
        .tree_mut()
        .set_text_selection(node, Some(Selection::new(0, 3)));
    runtime.build_frame().unwrap();
    let items: Vec<_> = runtime
        .scene()
        .ordered()
        .map(|(_, item)| item.clone())
        .collect();
    assert!(items.iter().any(
        |item| matches!(item, DisplayItem::Rect { fill, .. } if *fill == appearance.selection)
    ));
    assert!(items.iter().any(|item| matches!(item, DisplayItem::Rect { fill, bounds, .. } if *fill == appearance.caret && (bounds.w - 2.0).abs() < 0.001)));
    runtime.tree_mut().edit_text(node, |text| {
        if let TextBacking::Editable(editor) = &mut text.backing {
            editor.set_composition("ab", 0..2);
        }
    });
    runtime.build_frame().unwrap();
    assert!(runtime.scene().ordered().any(|(_, item)| matches!(item, DisplayItem::Rect { fill, bounds, .. } if *fill == appearance.ime_underline && (bounds.h - 1.0).abs() < 0.001)));
}

#[test]
fn source_text_appearance_preserves_float_colors_and_metrics_in_scene() {
    use aqua_core::{BackgroundPaint, Hsla};
    use aqua_ui::tree::HslTextAppearance;
    let color = |h, a| Hsla {
        h,
        s: 0.731,
        l: 0.421,
        a,
    };
    let gradient = BackgroundPaint::LinearGradient {
        angle: 180.0,
        color_space: aqua_core::GradientColorSpace::Oklab,
        stops: [
            aqua_core::BackgroundStop {
                percentage: 0.0,
                color: color(0.123, 0.37),
            },
            aqua_core::BackgroundStop {
                percentage: 1.0,
                color: color(0.321, 0.73),
            },
        ],
    };
    let appearance = HslTextAppearance {
        selection: gradient,
        caret: color(0.456, 1.0),
        caret_width: 2.0,
        ime_underline: color(0.789, 0.81),
        ime_underline_width: 1.0,
    };
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime
        .mount(|_| {
            Text::builder()
                .arg("hello")
                .editable(true)
                .hsl_text_appearance(appearance)
                .style(Style::new().width(px(200.0)).height(px(40.0)))
                .build()
        })
        .unwrap();
    runtime.set_viewport(400.0, 100.0, 2.0);
    let node = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| matches!(runtime.tree().get(*node).unwrap().kind, NodeKind::Text(_)))
        .unwrap();
    runtime.tree_mut().set_focused(Some(node));
    runtime
        .tree_mut()
        .set_text_selection(node, Some(Selection::new(0, 3)));
    runtime.build_frame().unwrap();
    assert!(runtime.scene().ordered().any(|(_, item)| matches!(item, DisplayItem::BackgroundPaint { background, .. } if *background == gradient)));
    assert!(runtime.scene().ordered().any(|(_, item)| matches!(item, DisplayItem::BackgroundPaint { bounds, background: BackgroundPaint::Solid(color), .. } if *color == appearance.caret && (bounds.w - 2.0).abs() < 0.001)));
    runtime.tree_mut().edit_text(node, |text| {
        if let TextBacking::Editable(editor) = &mut text.backing {
            editor.set_composition("ab", 0..2);
        }
    });
    runtime.build_frame().unwrap();
    assert!(runtime.scene().ordered().any(|(_, item)| matches!(item, DisplayItem::BackgroundPaint { bounds, background: BackgroundPaint::Solid(color), .. } if *color == appearance.ime_underline && (bounds.h - 1.0).abs() < 0.001)));
}

#[test]
fn text_without_an_appearance_paints_its_selection_with_the_runtime_background() {
    use aqua_core::{BackgroundPaint, Hsla};
    let background = BackgroundPaint::Solid(Hsla {
        h: 0.6,
        s: 0.5,
        l: 0.4,
        a: 1.0,
    });
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime
        .mount(|_| {
            Text::builder()
                .arg("hello")
                .editable(true)
                .style(Style::new().width(px(200.0)).height(px(40.0)))
                .build()
        })
        .unwrap();
    runtime.set_viewport(400.0, 100.0, 1.0);
    let node = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| matches!(runtime.tree().get(*node).unwrap().kind, NodeKind::Text(_)))
        .unwrap();
    runtime.tree_mut().set_focused(Some(node));
    runtime
        .tree_mut()
        .set_text_selection(node, Some(Selection::new(0, 3)));
    runtime.build_frame().unwrap();
    assert!(!runtime
        .scene()
        .ordered()
        .any(|(_, item)| matches!(item, DisplayItem::BackgroundPaint { .. })));
    runtime.set_selection_background(Some(background));
    runtime
        .tree_mut()
        .set_text_selection(node, Some(Selection::new(0, 4)));
    runtime.build_frame().unwrap();
    assert!(runtime.scene().ordered().any(|(_, item)| matches!(item, DisplayItem::BackgroundPaint { background: painted, .. } if *painted == background)));
    let rects = runtime.selection_rects();
    assert_eq!(rects.len(), 1);
    assert!(rects[0].w > 0.0 && rects[0].h > 0.0);
}

#[test]
fn selection_rects_follow_the_text_when_its_container_scrolls() {
    use aqua_ui::element::{Container, Scroll};
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime
        .mount(|_| {
            Scroll::new()
                .style(Style::new().width(px(200.0)).height(px(100.0)))
                .child(
                    Container::new()
                        .style(
                            Style::new()
                                .width(px(200.0))
                                .height(px(1000.0))
                                .flex_shrink(0.0),
                        )
                        .child(
                            Text::builder()
                                .arg("hello")
                                .editable(true)
                                .style(Style::new().width(px(200.0)).height(px(40.0)))
                                .build(),
                        )
                        .build(),
                )
                .build()
        })
        .unwrap();
    runtime.set_viewport(200.0, 100.0, 1.0);
    runtime.build_frame().unwrap();
    let find = |runtime: &Runtime, wanted: fn(&NodeKind) -> bool| {
        runtime
            .tree()
            .traverse()
            .into_iter()
            .find(|node| wanted(&runtime.tree().get(*node).unwrap().kind))
            .unwrap()
    };
    let text = find(&runtime, |kind| matches!(kind, NodeKind::Text(_)));
    let scroll = find(&runtime, |kind| matches!(kind, NodeKind::Scroll(_)));
    runtime.tree_mut().set_focused(Some(text));
    runtime
        .tree_mut()
        .set_text_selection(text, Some(Selection::new(0, 3)));
    runtime.build_frame().unwrap();
    let resting = runtime.selection_rects()[0];
    runtime
        .tree_mut()
        .scroll_to(scroll, aqua_core::Point::new(0.0, 30.0));
    runtime.build_frame().unwrap();
    let scrolled = runtime.selection_rects()[0];
    assert!((scrolled.y - (resting.y - 30.0)).abs() < 0.001);
    assert!((scrolled.x - resting.x).abs() < 0.001);
}

#[test]
fn an_app_can_select_a_range_of_selectable_text() {
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime
        .mount(|_| {
            Text::builder()
                .arg("hello world")
                .selectable(true)
                .style(Style::new().width(px(200.0)).height(px(40.0)))
                .build()
        })
        .unwrap();
    runtime.set_viewport(400.0, 100.0, 1.0);
    runtime.build_frame().unwrap();
    let node = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| matches!(runtime.tree().get(*node).unwrap().kind, NodeKind::Text(_)))
        .unwrap();
    assert!(runtime.select_text(node, 6..11));
    runtime.build_frame().unwrap();
    assert_eq!(runtime.selected_text().as_deref(), Some("world"));
    assert_eq!(runtime.selection_rects().len(), 1);
}
