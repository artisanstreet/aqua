use aqua_core::{InputEvent, NodeId, Point, ScrollDelta, Size};
use aqua_ui::binding::View;
use aqua_ui::element::{Container, Scroll};
use aqua_ui::layout::NaiveMeasurer;
use aqua_ui::scroll_gesture::{band, Overscroll, ScrollGesture, ScrollPhysics, LATCH_SECS};
use aqua_ui::style::{px, Axis, Style};
use aqua_ui::tree::UiTree;

fn node(index: u32) -> NodeId {
    NodeId::from_raw(aqua_core::RawId {
        index,
        generation: 0,
    })
}

#[test]
fn a_gesture_stays_latched_until_input_pauses() {
    let gesture = ScrollGesture::Idle.record(node(1), 1.0);
    assert_eq!(gesture.latched(1.0 + LATCH_SECS - 0.01), Some(node(1)));
    assert_eq!(gesture.latched(1.0 + LATCH_SECS + 0.01), None);
    let moved = gesture.record(node(2), 1.1);
    assert_eq!(moved.latched(1.1), Some(node(2)));
}

#[test]
fn the_band_resists_more_the_further_it_is_pulled() {
    let first = band(0.0, 40.0, 200.0);
    let second = band(first, 40.0, 200.0);
    assert!(first > 0.0 && second > 0.0 && second < first);
    let mut pulled = 0.0;
    for _ in 0..100 {
        pulled += band(pulled, 40.0, 200.0);
    }
    assert!(pulled <= 30.0 + 1e-3);
    assert!(band(-10.0, -40.0, 200.0) < 0.0);
}

fn nested() -> (UiTree, View, aqua_reactive::Runtime, NodeId, NodeId) {
    let runtime = aqua_reactive::Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());
    let inner = Scroll::new()
        .style(
            Style::new()
                .width(px(200.0))
                .height(px(100.0))
                .flex_shrink(0.0),
        )
        .child(
            Container::new()
                .style(
                    Style::new()
                        .width(px(200.0))
                        .height(px(300.0))
                        .flex_shrink(0.0),
                )
                .build(),
        )
        .build();
    let outer = view
        .set_content(
            &mut tree,
            vec![Scroll::new()
                .style(
                    Style::new()
                        .axis(Axis::Column)
                        .width(px(200.0))
                        .height(px(200.0)),
                )
                .child(inner)
                .child(
                    Container::new()
                        .style(
                            Style::new()
                                .width(px(200.0))
                                .height(px(600.0))
                                .flex_shrink(0.0),
                        )
                        .build(),
                )
                .build()],
        )
        .unwrap()[0];
    view.compute_layout(&mut tree, Size::new(200.0, 200.0), &NaiveMeasurer)
        .unwrap();
    let inner = tree.get(outer).unwrap().children[0];
    (tree, view, runtime, outer, inner)
}

fn scroll(tree: &mut UiTree, now: f64, y: f32) {
    tree.advance_control_clock(now);
    aqua_ui::events::dispatch_input(
        tree,
        &InputEvent::Scroll {
            at: Point::new(50.0, 50.0),
            delta: ScrollDelta { x: 0.0, y },
            source: aqua_core::ScrollSource::Wheel,
        },
    );
}

#[test]
fn a_latched_gesture_does_not_chain_into_the_outer_scroller() {
    let (mut tree, _view, _runtime, outer, inner) = nested();
    for step in 0..30 {
        scroll(&mut tree, 1.0 + f64::from(step) * 0.016, 20.0);
    }
    assert_eq!(tree.scroll_offset(inner), Some(Point::new(0.0, 200.0)));
    assert_eq!(tree.scroll_offset(outer), Some(Point::ZERO));
    scroll(&mut tree, 3.0, 20.0);
    assert_eq!(tree.scroll_offset(outer), Some(Point::new(0.0, 20.0)));
    scroll(&mut tree, 3.1, -20.0);
    assert_eq!(tree.scroll_offset(outer), Some(Point::ZERO));
    assert_eq!(tree.scroll_offset(inner), Some(Point::new(0.0, 200.0)));
}

#[test]
fn elastic_physics_reports_the_overscroll_a_clamped_gesture_could_not_apply() {
    let (mut tree, _view, _runtime, _outer, inner) = nested();
    tree.set_scroll_physics(ScrollPhysics {
        overscroll: Overscroll::Elastic,
    });
    scroll(&mut tree, 1.0, -30.0);
    assert_eq!(
        tree.take_overscroll(),
        vec![(inner, Point::new(0.0, -30.0))]
    );
    scroll(&mut tree, 1.01, 50.0);
    assert!(tree.take_overscroll().is_empty());
    tree.set_scroll_physics(ScrollPhysics::default());
    scroll(&mut tree, 2.0, -80.0);
    assert!(tree.take_overscroll().is_empty());
}

#[test]
fn a_vertical_swipe_over_a_horizontal_strip_bands_the_page_not_the_strip() {
    let runtime = aqua_reactive::Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());
    let strip = Scroll::new()
        .style(
            Style::new()
                .axis(Axis::Row)
                .width(px(200.0))
                .height(px(100.0))
                .flex_shrink(0.0),
        )
        .child(
            Container::new()
                .style(
                    Style::new()
                        .width(px(800.0))
                        .height(px(100.0))
                        .flex_shrink(0.0),
                )
                .build(),
        )
        .build();
    let page = view
        .set_content(
            &mut tree,
            vec![Scroll::new()
                .style(
                    Style::new()
                        .axis(Axis::Column)
                        .width(px(200.0))
                        .height(px(200.0)),
                )
                .child(strip)
                .child(
                    Container::new()
                        .style(
                            Style::new()
                                .width(px(200.0))
                                .height(px(600.0))
                                .flex_shrink(0.0),
                        )
                        .build(),
                )
                .build()],
        )
        .unwrap()[0];
    view.compute_layout(&mut tree, Size::new(200.0, 200.0), &NaiveMeasurer)
        .unwrap();
    tree.set_scroll_physics(ScrollPhysics {
        overscroll: Overscroll::Elastic,
    });
    scroll(&mut tree, 1.0, -30.0);
    assert_eq!(tree.take_overscroll(), vec![(page, Point::new(0.0, -30.0))]);
    scroll(&mut tree, 1.01, -30.0);
    assert_eq!(tree.take_overscroll(), vec![(page, Point::new(0.0, -30.0))]);
}
