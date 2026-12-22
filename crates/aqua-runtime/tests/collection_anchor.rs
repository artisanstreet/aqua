use std::rc::Rc;

use aqua_runtime::Runtime;
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::collection::{AnchorEdge, CollectionAnchor, HeightIntent, List};
use aqua_ui::element::{ui, Element};
use aqua_ui::style::{px, Length};

fn list() -> Element {
    List::new()
        .shared_items(Rc::new((0..400u64).collect()))
        .row_key(|row| *row)
        .revision(|_| Some(0))
        .row(|_| ui::Container::builder().height(40.0).build())
        .estimated_row_height(Length::Px(7.0))
        .style(
            aqua_ui::style::Style::new()
                .width(px(100.0))
                .height(px(200.0)),
        )
        .virtualize()
        .build()
        .with_key("list")
}

fn top(app: &Runtime, row: u64) -> f32 {
    let node = app.tree().find_by_key(row).expect("the row is mounted");
    app.tree().visual_rect(node).unwrap().y
}

#[test]
fn a_keyed_list_restores_its_reading_position_and_opens_a_row_frame_by_frame() {
    let mut app = Runtime::new(SharedFonts::new(), SharedRuns::new());
    app.set_viewport(100.0, 200.0, 2.0);
    app.mount(|_| list()).unwrap();
    let reading = CollectionAnchor {
        row: 250,
        edge: AnchorEdge::Start,
        offset: 12.0,
    };
    assert!(app.set_collection_anchor("list", reading));
    app.build_frame().unwrap();
    assert_eq!(top(&app, 250), -12.0);
    assert_eq!(app.collection_anchor("list"), Some(reading));

    let built = app.collection_work("list").unwrap().rows_built;
    for (fraction, below) in [(0.0, 28.0), (0.25, 38.0), (0.5, 48.0), (1.0, 68.0)] {
        assert!(app.set_collection_row_height("list", 251, HeightIntent::Fraction(fraction)));
        app.build_frame().unwrap();
        assert_eq!(top(&app, 250), -12.0);
        assert_eq!(top(&app, 252), below);
    }
    let rebuilt = app.collection_work("list").unwrap().rows_built - built;
    assert!(rebuilt <= 2, "{rebuilt}");
    assert!(!app.set_collection_row_height("list", 9_999, HeightIntent::Natural));
    assert!(!app.set_collection_anchor("missing", reading));
    assert_eq!(app.collection_anchor("missing"), None);
}
