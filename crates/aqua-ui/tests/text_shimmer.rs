use aqua_core::{
    geometry::Transform2D,
    scene::{HslTextShimmer, TextRun, TextShimmer},
    DisplayItem, HslTextColor, Oklch, Point, Rect, Size,
};
use aqua_reactive::Runtime;
use aqua_ui::{
    binding::View,
    element::{Canvas, Container, Element, Scroll, Text},
    layout::NaiveMeasurer,
    style::{Length, Style},
    tree::UiTree,
};
use std::time::Duration;

const SHIMMER: TextShimmer = TextShimmer {
    key: 7,
    spread: 50.0,
    target: HslTextColor {
        hue_degrees: 0.0,
        saturation: 0.0,
        lightness: 1.0,
        alpha: 1.0,
    },
    duration: Duration::from_secs(2),
    delay: Duration::ZERO,
};

fn label(text: &str, above: f32) -> Element {
    Container::column()
        .child(
            Container::new()
                .width(Length::Px(120.0))
                .height(Length::Px(above))
                .build(),
        )
        .child(
            Container::new()
                .width(Length::Px(120.0))
                .height(Length::Px(24.0))
                .style(Style::new().text_shimmer(SHIMMER))
                .child(Text::new(text).build())
                .build()
                .with_key("label"),
        )
        .build()
}

fn scopes(tree: &mut UiTree) -> Vec<HslTextShimmer> {
    tree.emit_scene()
        .into_iter()
        .filter_map(|(_, item)| match item {
            DisplayItem::PushHslTextShimmer(shimmer) => Some(shimmer),
            _ => None,
        })
        .collect()
}

#[test]
fn a_rebuilt_element_keeps_its_shimmer_in_the_very_next_scene() {
    let runtime = Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());
    view.set_content(&mut tree, vec![label("Compacting", 0.0)])
        .unwrap();
    tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
        .unwrap();
    let first = scopes(&mut tree);
    assert_eq!(first.len(), 1, "the styled box opens one shimmer scope");
    assert_eq!(first[0].key, SHIMMER.key);
    assert_eq!(
        (
            first[0].map.bounds.y,
            first[0].map.bounds.w,
            first[0].map.bounds.h
        ),
        (0.0, 120.0, 24.0),
        "the sweep spans the element's own box"
    );

    view.set_content(&mut tree, vec![label("Compacted", 40.0)])
        .unwrap();
    tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
        .unwrap();
    let rebuilt = scopes(&mut tree);
    assert_eq!(
        rebuilt.len(),
        1,
        "a rebuild must not produce a scene without the shimmer"
    );
    assert_eq!(rebuilt[0].key, SHIMMER.key, "the clock identity survives");
    assert_eq!(
        rebuilt[0].map.bounds.y, 40.0,
        "the sweep follows the element when layout moves it"
    );
}

fn painted_label(shimmer: Option<TextShimmer>) -> Element {
    let style = Style::new()
        .width(Length::Px(120.0))
        .height(Length::Px(24.0))
        .flex_shrink(0.0);
    let style = match shimmer {
        Some(shimmer) => style.text_shimmer(shimmer),
        None => style,
    };
    Canvas::new()
        .style(style)
        .on_paint(|rect| {
            vec![DisplayItem::Text {
                gradient: None,
                at: [rect.x, rect.y],
                run: TextRun { id: 1, revision: 1 },
                color: Oklch::WHITE,
                opacity: 1.0,
            }]
        })
        .build()
}

fn scrolled_scene(content: Element) -> Vec<DisplayItem> {
    let runtime = Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());
    let root = view
        .set_content(
            &mut tree,
            vec![Scroll::new()
                .style(
                    Style::new()
                        .width(Length::Px(400.0))
                        .height(Length::Px(300.0)),
                )
                .child(
                    Container::column()
                        .style(Style::new().flex_shrink(0.0).height(Length::Px(1100.0)))
                        .child(
                            Container::new()
                                .width(Length::Px(120.0))
                                .height(Length::Px(700.0))
                                .build(),
                        )
                        .child(content)
                        .build(),
                )
                .build()],
        )
        .unwrap()[0];
    tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
        .unwrap();
    assert!(tree.scroll_to(root, Point::new(0.0, 500.0)));
    tree.compute_layout(Size::new(400.0, 400.0), &NaiveMeasurer)
        .unwrap();
    tree.emit_scene()
        .into_iter()
        .map(|(_, item)| item)
        .collect()
}

fn sweep_and_text_on_screen(scene: &[DisplayItem]) -> (Rect, Point) {
    let mut worlds = vec![Transform2D::IDENTITY];
    let mut sweep = None;
    let mut text = None;
    for item in scene {
        let world = *worlds.last().expect("the root transform stays");
        match item {
            DisplayItem::PushTransform(local) => worlds.push(local.then(world)),
            DisplayItem::PopTransform => {
                worlds.pop();
            }
            DisplayItem::PushHslTextShimmer(shimmer) => {
                let origin = world.apply(shimmer.map.bounds.origin());
                sweep = Some(Rect::from_origin_size(origin, shimmer.map.bounds.size()));
            }
            DisplayItem::Text { at, .. } => text = Some(world.apply(Point::new(at[0], at[1]))),
            _ => {}
        }
    }
    (
        sweep.expect("the label opens a shimmer scope"),
        text.expect("the label draws its text"),
    )
}

fn assert_sweeps_its_text(content: Element) {
    let (sweep, text) = sweep_and_text_on_screen(&scrolled_scene(content));
    assert!(
        (sweep.y - text.y).abs() < 1.0 && (sweep.x - text.x).abs() < 1.0,
        "sweep {sweep:?} sits on text drawn at {text:?}"
    );
    assert!(
        (text.y - 200.0).abs() < 1.0,
        "the label scrolled into view at {text:?}"
    );
}

#[test]
fn a_scrolled_shimmer_sweeps_where_its_text_is_drawn() {
    assert_sweeps_its_text(label("Thinking", 0.0));
}

#[test]
fn a_scrolled_canvas_shimmer_sweeps_where_its_painter_draws() {
    assert_sweeps_its_text(painted_label(Some(SHIMMER)));
}

#[test]
fn a_scrolled_shimmer_sweeps_the_text_a_child_canvas_paints() {
    assert_sweeps_its_text(
        Container::new()
            .width(Length::Px(120.0))
            .height(Length::Px(24.0))
            .style(Style::new().flex_shrink(0.0).text_shimmer(SHIMMER))
            .child(painted_label(None))
            .build(),
    );
}
