//! Facade factory tests: canonical `Aqua::` builders, iterator children,
//! and the `List`/`Table`/`Column` + `fr` vocabulary (single source:
//! `aqua_ui::collection`).
//!
//! All cases mount through the real `UiApp` layout/scene path (headless).
//! Virtualized behavior is covered by `collections_conformance.rs`.

use aqua::{fr, px, Style, UiApp};
use aqua_core::Oklch;
use aqua_ui::tree::NodeKind;

fn host() -> UiApp {
    let fonts = aqua_text::SharedFonts::new();
    let runs = aqua_text::SharedRuns::new();
    UiApp::new(fonts, runs)
}

fn frame(app: &mut UiApp) {
    app.sync().expect("sync drains");
    app.set_viewport(800.0, 600.0, 1.0);
    app.build_frame().expect("frame builds");
    assert_eq!(app.build_error(), None);
}

fn texts(app: &UiApp) -> Vec<String> {
    app.tree()
        .traverse()
        .into_iter()
        .filter_map(|n| match app.tree().get(n).map(|r| &r.kind) {
            Some(NodeKind::Text(t)) if !t.is_editable() && !t.text().is_empty() => {
                Some(t.text().to_string())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn every_widget_factory_mounts() {
    let mut app = host();
    let image = aqua_core::ImageId::from_raw(aqua_core::RawId {
        index: 7,
        generation: 0,
    });
    let (sig, _set) = app.scope().signal(String::from("dyn"));
    app.mount(|_| {
        aqua::ui::Container::new()
            .child(aqua::ui::Text::new("hello").build())
            .child(
                aqua::ui::Button::builder()
                    .child(aqua::ui::Text::new("go").build())
                    .build(),
            )
            .child(
                aqua::ui::Scroll::new()
                    .child(aqua::ui::Text::new("scroll").build())
                    .build(),
            )
            .child(aqua::ui::Canvas::new().build())
            .child(aqua::ui::Viewport3D::new().build())
            .child(aqua::ui::Checkbox::new("check").checked(true).build())
            .child(aqua::ui::Slider::new(0.5).build())
            .child(aqua::ui::Dropdown::new("open").build())
            .child(
                aqua::ui::Tabs::new()
                    .tabs(vec!["a".into(), "b".into()])
                    .selected(0)
                    .build(),
            )
            .child(
                aqua::ui::Fragment::new()
                    .child(aqua::ui::Text::new("frag").build())
                    .build(),
            )
            .child(aqua::ui::Dynamic::new(sig).build())
            .child(aqua::ui::Media::new(image).build())
            .build()
    })
    .expect("mount factories");
    app.set_viewport(800.0, 600.0, 1.0);
    frame(&mut app);
    assert!(app.scene().ordered().count() > 0);
    let labels = texts(&app);
    for want in ["hello", "go", "scroll", "check", "open", "frag", "dyn"] {
        assert!(
            labels.iter().any(|t| t == want),
            "missing {want}: {labels:?}"
        );
    }
}

#[test]
fn text_factory_takes_literals_and_signals() {
    let mut app = host();
    let (sig, set_sig) = app.scope().signal(String::from("one"));
    app.mount(|_| {
        aqua::ui::Container::new()
            .child(aqua::ui::Text::new("literal").build())
            .child(aqua::ui::Text::new(sig).build())
            .build()
    })
    .unwrap();
    app.set_viewport(400.0, 300.0, 1.0);
    frame(&mut app);
    assert!(texts(&app).iter().any(|t| t == "one"));
    set_sig.set("two".to_string());
    frame(&mut app);
    assert!(texts(&app).iter().any(|t| t == "two"));
}

#[test]
fn array_vec_and_lazy_iter_children_keep_order() {
    let from_array = aqua::ui::Container::new()
        .children([
            aqua::ui::Text::new("a").build(),
            aqua::ui::Text::new("b").build(),
        ])
        .child(aqua::ui::Text::new("c").build())
        .build();
    let parts: Vec<_> = ["x", "y"]
        .into_iter()
        .map(|t| aqua::ui::Text::new(t).build())
        .collect();
    let from_vec = aqua::ui::Container::new().children(parts).build();
    let lazy = aqua::ui::Container::new()
        .children((0..5u64).map(|i| aqua::ui::Text::new(format!("row-{i}")).build().with_key(i)))
        .build();
    for (element, expected) in [
        (from_array, vec!["a".to_string(), "b".into(), "c".into()]),
        (from_vec, vec!["x".to_string(), "y".into()]),
        (lazy, (0..5).map(|i| format!("row-{i}")).collect()),
    ] {
        let mut app = host();
        app.mount(|_| element).unwrap();
        frame(&mut app);
        let labels = texts(&app);
        let positions: Vec<_> = expected
            .iter()
            .map(|w| labels.iter().position(|t| t == w).expect("child present"))
            .collect();
        assert!(
            positions.windows(2).all(|w| w[0] < w[1]),
            "children keep order: {labels:?}"
        );
    }
}

#[test]
fn app_config_window_style_factories_compose() {
    let app = aqua::App::new().config(
        aqua::Config::default().window(
            aqua::Window::new()
                .title("factories")
                .size(px(760.0), px(560.0))
                .min_size(px(480.0), px(360.0)),
        ),
    );
    let _ = app;
    let style = aqua::style::Style::new()
        .width(px(120.0))
        .background(Oklch::WHITE);
    assert!(!style.is_empty());
    let composed = Style::compose(&[style]);
    assert_eq!(
        composed.resolve_layout().width,
        aqua::style::Extent::Length(aqua_ui::style::Length::Px(120.0))
    );
}

#[test]
fn fr_is_a_table_track_not_a_length() {
    // `fr` must not extend `Length`: it builds the peer's distinct
    // `ColumnWidth` track type (single source: `aqua_ui::collection`).
    // Column widths accept both spellings; types prove the separation.
    fn assert_track(_: aqua::ColumnWidth) {}
    assert_track(fr(2.0));
    assert_track(px(120.0).into());
    let _: aqua::ColumnBuilder<u64> = aqua::ui::ColumnBuilder::new("c").width(px(80.0));
    let _: aqua::ColumnBuilder<u64> = aqua::ui::ColumnBuilder::new("c").width(fr(1.0));
}

#[test]
fn list_factory_builds_keyed_rows_through_ui_app() {
    #[derive(Clone)]
    struct Item(u64, String);
    let items: Vec<Item> = (0..32u64).map(|i| Item(i, format!("item-{i}"))).collect();
    // Unvirtualized default: mounts every row through the same row factories.
    let mut app = host();
    app.mount(|_| {
        aqua::ui::List::new()
            .items(items.iter().cloned())
            .key(|it: &Item| it.0)
            .row(|it: &Item| aqua::ui::Text::new(it.1.clone()).build())
            .styles([Style::new().gap(4.0)])
            .build()
    })
    .unwrap();
    app.set_viewport(600.0, 800.0, 1.0);
    frame(&mut app);
    let labels = texts(&app);
    assert_eq!(labels.iter().filter(|t| t.starts_with("item-")).count(), 32);
    assert_eq!(app.build_error(), None);
    // Virtualization opt-in: same call sites plus `.virtualize()`.
    let mut app = host();
    app.mount(|_| {
        aqua::ui::List::new()
            .items(items.iter().cloned())
            .key(|it: &Item| it.0)
            .row(|it: &Item| aqua::ui::Text::new(it.1.clone()).build())
            .virtualize()
            .build()
    })
    .unwrap();
    app.set_viewport(600.0, 800.0, 1.0);
    frame(&mut app);
    assert_eq!(app.build_error(), None);
}

#[test]
fn table_factory_shares_one_width_plan_with_real_headers() {
    #[derive(Clone)]
    struct Item(u64, String, u64);
    let items: Vec<Item> = (0..16u64)
        .map(|i| Item(i, format!("name-{i}"), 100 - i))
        .collect();
    let mut app = host();
    app.mount(|_| {
        aqua::ui::Table::new()
            .items(items.iter().cloned())
            .key(|it: &Item| it.0)
            .columns([
                aqua::ui::ColumnBuilder::new("name")
                    .header(|| aqua::ui::Text::new("Name").build())
                    .cell(|it: &Item| aqua::ui::Text::new(it.1.clone()).build())
                    .width(fr(2.0))
                    .build(),
                aqua::ui::ColumnBuilder::new("value")
                    .header(|| aqua::ui::Text::new("Value").build())
                    .cell(|it: &Item| aqua::ui::Text::new(format!("{}", it.2)).build())
                    .width(px(90.0))
                    .build(),
            ])
            .header_styles([Style::new().gap(4.0)])
            .row_styles([Style::new().gap(4.0)])
            .virtualize()
            .build()
    })
    .unwrap();
    app.set_viewport(700.0, 600.0, 1.0);
    frame(&mut app);
    let labels = texts(&app);
    // Real header text (not fake controls) plus body cells.
    assert!(labels.iter().any(|t| t == "Name"), "{labels:?}");
    assert!(labels.iter().any(|t| t == "Value"), "{labels:?}");
    assert!(labels.iter().any(|t| t == "name-0"), "{labels:?}");
    assert_eq!(app.build_error(), None);
}
