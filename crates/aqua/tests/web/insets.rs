use aqua_protocol::ViewInsets;

#[path = "../../src/web/insets.rs"]
#[allow(dead_code)]
mod insets;

use insets::{view_insets, Edges, Page, Typing};

fn phone() -> Page {
    Page {
        canvas: Edges {
            top: 0.0,
            right: 390.0,
            bottom: 844.0,
            left: 0.0,
        },
        width: 390.0,
        height: 844.0,
        safe_area: Edges {
            top: 47.0,
            right: 0.0,
            bottom: 34.0,
            left: 0.0,
        },
        visible_bottom: 844.0,
        zoom: 1.0,
    }
}

#[test]
fn the_keyboard_counts_only_while_typing_on_an_unzoomed_page() {
    let covered = Page {
        visible_bottom: 508.0,
        ..phone()
    };
    let shown = view_insets(covered, Typing::Active);
    assert_eq!(
        (shown.keyboard, shown.bottom, shown.top),
        (336.0, 34.0, 47.0)
    );
    assert_eq!(view_insets(covered, Typing::Inactive).keyboard, 0.0);
    let zoomed = Page {
        zoom: 2.0,
        ..covered
    };
    assert_eq!(view_insets(zoomed, Typing::Active).keyboard, 0.0);
}

#[test]
fn a_canvas_away_from_the_screen_edges_has_no_insets() {
    let embedded = Page {
        canvas: Edges {
            top: 100.0,
            right: 370.0,
            bottom: 500.0,
            left: 20.0,
        },
        visible_bottom: 508.0,
        ..phone()
    };
    assert_eq!(view_insets(embedded, Typing::Active), ViewInsets::NONE);
}

#[test]
fn scrolling_past_the_canvas_does_not_create_a_notch_or_keyboard() {
    let mut page = phone();
    page.canvas.top = -170.0;
    page.canvas.bottom = 20.0;
    page.canvas.left = -15.0;
    page.canvas.right = 405.0;
    let shown = view_insets(page, Typing::Active);
    assert_eq!(
        shown,
        ViewInsets {
            top: 20.0,
            ..ViewInsets::NONE
        }
    );
    page.canvas.bottom = -5.0;
    assert_eq!(view_insets(page, Typing::Active), ViewInsets::NONE);

    page.canvas.top = 800.0;
    page.canvas.bottom = 900.0;
    page.visible_bottom = 508.0;
    let shown = view_insets(page, Typing::Active);
    assert_eq!(
        shown,
        ViewInsets {
            bottom: 34.0,
            keyboard: 44.0,
            ..ViewInsets::NONE
        }
    );
    page.canvas.left = 400.0;
    assert_eq!(view_insets(page, Typing::Active), ViewInsets::NONE);
}
