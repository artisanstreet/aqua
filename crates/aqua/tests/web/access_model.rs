use aqua_core::{NodeId, Point, RawId, Rect, Role, ScrollSemantics, SemanticNode};
use aqua_protocol::{A11yNode, A11yRunContent, A11yText, A11yTextRun};

#[path = "../../src/web/access_model.rs"]
#[allow(dead_code)]
mod access_model;

use access_model::{
    child_origin, inline_content, project_web_node, Area, InlineContent, Origin, TextLines,
};

fn node(index: u32, role: Role, bounds: Rect) -> A11yNode {
    let id = NodeId::from_raw(RawId {
        index,
        generation: 0,
    });
    A11yNode {
        text: None,
        semantic: SemanticNode::new(id, role),
        bounds: Some(bounds),
        scroll: Point::new(0.0, 0.0),
        children: Vec::new(),
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

fn list_scrolled_by(offset: f32) -> A11yNode {
    let mut list = node(1, Role::ScrollRegion, rect(16.0, 227.0, 420.0, 160.0));
    list.semantic.scroll = Some(ScrollSemantics {
        x: 0.0,
        y: f64::from(offset),
        x_max: 0.0,
        y_max: 2000.0,
    });
    list.scroll = Point::new(0.0, offset);
    list
}

#[test]
fn rows_of_a_scrolled_list_stay_under_what_the_canvas_shows() {
    let content_top = 227.0 + 38.0 * 7.0;
    let mirrored = |offset: f32| {
        let row = rect(16.0, content_top - offset, 420.0, 32.0);
        let origin = child_origin(&list_scrolled_by(offset), Origin::default());
        (Area::within(row, origin), row.y)
    };
    for offset in [0.0, 200.0, 333.3] {
        let (area, shown_at) = mirrored(offset);
        let native = 227.0 + area.y - offset;
        assert!((native - shown_at).abs() < 0.05);
        assert_eq!(area, mirrored(0.0).0);
    }
}

#[test]
fn moving_a_text_leaves_its_mirrored_runs_untouched() {
    let paragraph = |top: f32| {
        let mut paragraph = node(2, Role::Text, rect(10.0, top, 200.0, 20.0));
        paragraph.text = Some(A11yText {
            runs: vec![A11yTextRun {
                bounds: rect(12.5, top + 1.1, 40.0, 18.0),
                content: A11yRunContent {
                    text: "Hello".to_owned(),
                    byte_start: 0,
                    character_lengths: vec![1; 5],
                    word_starts: vec![0],
                    character_positions: vec![0.0; 5],
                    character_widths: vec![8.0; 5],
                    rtl: false,
                }
                .into(),
            }],
            selection: None,
            selection_enabled: false,
            links: Vec::new(),
        });
        paragraph
    };
    let inline = |node: &A11yNode| {
        inline_content(
            node,
            &project_web_node(node, true, TextLines::Single),
            Origin::default(),
            true,
            (1.0, 1.0),
        )
    };
    let resting = inline(&paragraph(100.0));
    assert!(matches!(resting.as_slice(), [InlineContent::Run { .. }]));
    assert_eq!(resting, inline(&paragraph(1733.37)));
}
