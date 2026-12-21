use aqua::style::Style;
use aqua::ui::Canvas;
use aqua::web::prepare;
use aqua::{px, App, UiApp};
use aqua_core::geometry::{CornerRadii, Insets};
use aqua_core::scene::{QuadPulse, Spin};
use aqua_core::{DisplayItem, Oklch};
use wasm_bindgen::JsCast;
use wasm_bindgen_test::wasm_bindgen_test;
use web_sys::{Animation, CanvasRenderingContext2d, HtmlCanvasElement};

#[wasm_bindgen_test]
async fn a_pulse_keeps_its_phase_across_repaints_and_stops_with_the_work() {
    let browser = web_sys::window().unwrap();
    let document = browser.document().unwrap();
    let canvas: HtmlCanvasElement = document
        .create_element("canvas")
        .unwrap()
        .dyn_into()
        .unwrap();
    canvas
        .set_attribute("style", "width:160px;height:90px;display:block")
        .unwrap();
    document.body().unwrap().append_child(&canvas).unwrap();
    let prior = document.get_animations();
    let aqua = App::new().into_runtime().unwrap();
    let mut ui = UiApp::new(aqua.fonts().clone(), aqua.runs().clone());
    let (signal, update) = ui.scope().signal(Some("#0066ff"));
    ui.mount_reactive((signal,), |(value,)| {
        Canvas::new()
            .style(Style::new().width(px(60.0)).height(px(30.0)))
            .on_paint(move |bounds| {
                let Some(hex) = value else {
                    return Vec::new();
                };
                vec![
                    DisplayItem::PushQuadPulse(QuadPulse {
                        start_ms: 0,
                        period_ms: 1600,
                        min_opacity: 0.4,
                    }),
                    DisplayItem::Quad {
                        bounds,
                        corners: CornerRadii::default(),
                        fill: Oklch::from_hex(hex).unwrap(),
                        border_widths: Insets::uniform(0.0),
                        border_color: Oklch::TRANSPARENT,
                        dashed: false,
                    },
                    DisplayItem::PopQuadPulse,
                ]
            })
            .build()
    })
    .unwrap();
    let app = prepare(canvas.clone())
        .await
        .unwrap()
        .run(aqua, ui, "Activity".to_owned())
        .unwrap();
    app.tick_for_test();
    let animations = || {
        document
            .get_animations()
            .iter()
            .filter(|a| !prior.includes(a, 0))
            .collect::<Vec<_>>()
    };
    let first = animations();
    assert_eq!(first.len(), 1);
    let pulse: Animation = first[0].clone().dyn_into().unwrap();
    let root = canvas.parent_element().unwrap();
    let dot = root.query_selector(":scope > div canvas").unwrap().unwrap();
    let opacity = || {
        browser
            .get_computed_style(&dot)
            .unwrap()
            .unwrap()
            .get_property_value("opacity")
            .unwrap()
            .parse::<f32>()
            .unwrap()
    };
    pulse.pause().unwrap();
    pulse.set_current_time(Some(0.0));
    assert!((opacity() - 1.0).abs() < 0.001);
    pulse.set_current_time(Some(800.0));
    assert!((opacity() - 0.4).abs() < 0.001);
    update.set(Some("#ff3300"));
    app.tick_for_test();
    assert_eq!(animations(), first);
    assert!((opacity() - 0.4).abs() < 0.001);
    update.set(None);
    app.tick_for_test();
    assert!(animations().is_empty());
    assert!(!dot.is_connected());
    drop(app);
    canvas.remove();
}

#[wasm_bindgen_test]
async fn a_software_spinner_keeps_its_painted_pixels_while_the_browser_rotates_it() {
    let browser = web_sys::window().unwrap();
    let document = browser.document().unwrap();
    let canvas: HtmlCanvasElement = document
        .create_element("canvas")
        .unwrap()
        .dyn_into()
        .unwrap();
    canvas
        .set_attribute("style", "width:128px;height:80px;display:block")
        .unwrap();
    document.body().unwrap().append_child(&canvas).unwrap();
    let prior = document.get_animations();
    let aqua = App::new().into_runtime().unwrap();
    let mut ui = UiApp::new(aqua.fonts().clone(), aqua.runs().clone());
    ui.mount(|_| {
        Canvas::new()
            .style(Style::new().width(px(36.0)).height(px(16.0)))
            .on_paint(|bounds| {
                vec![
                    DisplayItem::PushSpin(Spin {
                        center: bounds.center(),
                        period_ms: 1000,
                    }),
                    DisplayItem::Quad {
                        bounds,
                        corners: CornerRadii::default(),
                        fill: Oklch::from_hex("#ff0000").unwrap(),
                        border_widths: Insets::uniform(0.0),
                        border_color: Oklch::TRANSPARENT,
                        dashed: false,
                    },
                    DisplayItem::PopSpin,
                ]
            })
            .build()
    })
    .unwrap();
    super::software::intercept();
    let prepared = prepare(canvas.clone()).await;
    super::software::restore();
    let app = prepared.unwrap().run(aqua, ui, "Work".to_owned()).unwrap();
    app.tick_for_test();
    let spin = document
        .get_animations()
        .iter()
        .find(|a| !prior.includes(a, 0))
        .unwrap()
        .dyn_into::<Animation>()
        .unwrap();
    let tile: HtmlCanvasElement = canvas
        .parent_element()
        .unwrap()
        .query_selector(":scope > div canvas")
        .unwrap()
        .unwrap()
        .dyn_into()
        .unwrap();
    let context: CanvasRenderingContext2d =
        tile.get_context("2d").unwrap().unwrap().dyn_into().unwrap();
    let center = || {
        context
            .get_image_data(
                f64::from(tile.width() / 2),
                f64::from(tile.height() / 2),
                1.0,
                1.0,
            )
            .unwrap()
            .data()
            .0
    };
    spin.pause().unwrap();
    spin.set_current_time(Some(0.0));
    let shape = tile.get_bounding_client_rect();
    let paint = center();
    assert!(paint[0] > 240 && paint[1] < 20 && paint[3] > 240);
    spin.set_current_time(Some(125.0));
    assert!(tile.get_bounding_client_rect().width() > shape.width());
    assert_eq!(center(), paint);
    drop(app);
    assert!(!tile.is_connected());
    canvas.remove();
}
