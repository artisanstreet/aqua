use aqua::{ui::Container, UiApp};
use aqua_core::{Insets, Point, Rect};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::{
    overlay::{Align, Placement, Side},
    popup::PopupOptions,
};

#[test]
fn measured_popup_can_reposition_without_clamping_and_switch_sides() {
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        Container::new()
            .width(200.0)
            .height(200.0)
            .child(
                Container::new()
                    .width(20.0)
                    .height(10.0)
                    .build()
                    .with_key("anchor")
                    .focusable(true),
            )
            .build()
    })
    .unwrap();
    app.set_viewport(200.0, 200.0, 1.0);
    app.build_frame().unwrap();
    assert!(app.focus_key("anchor"));
    let owner = app.tree().focused().unwrap();
    let anchor = app.tree().visual_rect(owner).unwrap();
    let mut options = PopupOptions::tooltip();
    options.placement = Placement {
        preferred: Side::After,
        align: Align::Center,
        gap: 8.0,
        margin: 0.0,
        flip: false,
        centered: false,
    };
    let overlay = app
        .open_popup_measured(
            owner,
            Container::new().width(100.0).height(100.0).build(),
            options,
        )
        .unwrap();
    let contained = app.host().service().bounds(overlay).unwrap();
    assert!(contained.y >= 0.0);
    let uncontained = app.set_popup_uncontained(overlay, true).unwrap();
    assert_eq!(
        uncontained,
        Rect::from_edges(
            anchor.right() + 8.0,
            anchor.y + (anchor.h - 100.0) / 2.0,
            anchor.right() + 108.0,
            anchor.y + (anchor.h + 100.0) / 2.0
        )
    );
    let left = app
        .set_popup_placement(
            overlay,
            Placement {
                preferred: Side::Before,
                align: Align::Center,
                gap: 8.0,
                margin: 0.0,
                flip: false,
                centered: false,
            },
        )
        .unwrap();
    assert_eq!(left.x, anchor.x - 108.0);
    assert_eq!(left.y, uncontained.y);
    app.set_viewport(150.0, 150.0, 1.0);
    app.build_frame().unwrap();
    assert_eq!(app.host().service().bounds(overlay).unwrap().x, left.x);
    assert!(app.close_popup(overlay));
    assert!(app
        .set_popup_placement(overlay, Placement::below())
        .is_none());
}

#[test]
fn menus_stay_clear_of_the_notch_and_move_when_the_keyboard_arrives() {
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        Container::new()
            .width(400.0)
            .height(800.0)
            .build()
            .with_key("page")
            .focusable(true)
    })
    .unwrap();
    app.set_viewport(400.0, 800.0, 1.0);
    app.set_overlay_insets(Insets {
        left: 0.0,
        right: 0.0,
        top: 47.0,
        bottom: 34.0,
    });
    app.build_frame().unwrap();
    assert!(app.focus_key("page"));
    let owner = app.tree().focused().unwrap();
    let mut open_at = |y: f32| {
        let mut options = PopupOptions::dialog();
        options.at = Some(Point::new(10.0, y));
        options.placement = Placement::below();
        options.placement.margin = 0.0;
        let menu = Container::new().width(100.0).height(200.0).build();
        app.open_popup_measured(owner, menu, options).unwrap()
    };
    let top = open_at(0.0);
    let bottom = open_at(700.0);
    let bounds = |app: &UiApp, overlay| app.host().service().bounds(overlay).unwrap();
    assert_eq!(bounds(&app, top).y, 47.0);
    assert!(bounds(&app, bottom).bottom() <= 766.0);
    app.set_overlay_insets(Insets {
        left: 0.0,
        right: 0.0,
        top: 47.0,
        bottom: 336.0,
    });
    assert!(bounds(&app, bottom).bottom() <= 464.0);
    assert_eq!(bounds(&app, top).y, 47.0);
}
