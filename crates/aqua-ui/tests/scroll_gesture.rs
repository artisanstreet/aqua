use aqua_core::{InputEvent, NodeId, Point, ScrollDelta, Size};
use aqua_ui::binding::View;
use aqua_ui::element::{Container, Scroll};
use aqua_ui::layout::NaiveMeasurer;
use aqua_ui::scroll_gesture::{ScrollGesture, LATCH_SECS};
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
