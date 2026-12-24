use aqua_core::Oklch;
use aqua_protocol::{
    LayerItem, Machine, RenderDiagnostic, RenderDiagnosticKind, RenderEvent, RuntimeInput,
};
use aqua_runtime::{emit_scene_diff, Diagnostic, LocatedRender, Runtime};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::ui::{Container, Text};
use aqua_ui::element::Element;
use aqua_ui::incremental::{FullEmission, FullLayout};
use aqua_ui::style::Style;

const ROWS: usize = 40;

fn runtime() -> Runtime {
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime.set_viewport(400.0, 800.0, 1.0);
    runtime
}

fn rows(first: &str) -> Element {
    Container::column()
        .children((0..ROWS).map(|index| {
            let label = match index {
                0 => first.to_owned(),
                _ => format!("row {index}"),
            };
            Text::new(label).width(200).height(16).build()
        }))
        .build()
}

#[test]
fn the_first_frame_and_an_idle_frame_account_for_their_own_work() {
    let mut runtime = runtime();
    runtime.mount(|_| rows("first")).unwrap();
    runtime.build_frame().unwrap();
    emit_scene_diff(runtime.scene_mut());
    runtime.tree().emit_semantics();
    let first = runtime.last_work();
    assert_eq!(first.elements_built, ROWS + 1);
    assert!(first.text_bytes_shaped >= "row 1".len() * (ROWS - 1));
    assert_eq!(first.full_emission, Some(FullEmission::NoCachedScene));
    assert_eq!(first.full_layout, Some(FullLayout::FirstLayout));
    assert!(first.ops_sent >= ROWS);
    assert!(first.semantics_nodes >= ROWS);

    runtime.build_frame().unwrap();
    let idle = runtime.last_work();
    assert_eq!(idle.elements_built, 0);
    assert_eq!(idle.text_bytes_shaped, 0);
    assert_eq!(idle.ops_emitted, 0);
    assert_eq!(idle.ops_sent, 0);
    assert_eq!(idle.semantics_nodes, 0);
    assert_eq!((idle.full_emission, idle.full_layout), (None, None));
}

#[test]
fn a_signal_write_is_charged_to_the_frame_that_shows_it() {
    let mut runtime = runtime();
    let scope = runtime.scope().clone();
    let (count, set_count) = scope.signal(1u32);
    let label = scope.derive1(&count, |count| count.to_string());
    runtime
        .mount(|_| {
            Container::column()
                .child(Text::new(label).width(80).height(16))
                .child(rows("other"))
                .build()
        })
        .unwrap();
    runtime.build_frame().unwrap();
    emit_scene_diff(runtime.scene_mut());
    set_count.set(2);
    runtime.build_frame().unwrap();
    emit_scene_diff(runtime.scene_mut());
    let work = runtime.last_work();
    assert_eq!(work.derives_run, 1);
    assert_eq!(work.elements_built, 0);
    assert_eq!(work.ops_emitted, 1);
    assert_eq!(work.ops_sent, 1);
    assert_eq!(work.full_emission, None);
}

#[test]
fn a_full_emission_names_its_reason() {
    let mut runtime = runtime();
    runtime.mount(|_| rows("first")).unwrap();
    runtime.build_frame().unwrap();
    runtime.refresh(vec![rows("changed")]).unwrap();
    runtime.build_frame().unwrap();
    let rebuilt = runtime.last_work();
    assert_eq!(rebuilt.elements_built, ROWS + 1);
    assert_eq!(rebuilt.full_emission, Some(FullEmission::MostNodesChanged));
    runtime.set_viewport(400.0, 700.0, 1.0);
    runtime.build_frame().unwrap();
    assert_eq!(
        runtime.last_work().full_emission,
        Some(FullEmission::ViewportChanged)
    );
}

#[test]
fn a_render_diagnostic_is_located_and_reported_once() {
    let mut runtime = runtime();
    let declared = line!() + 1;
    let moving = Container::new().style(Style::new().background(Oklch::WHITE));
    runtime
        .mount(|_| Container::new().child(moving).build())
        .unwrap();
    runtime.build_frame().unwrap();
    let node = runtime.scene().ordered().next().unwrap().0;
    let diagnostic = RenderDiagnostic {
        node,
        kind: RenderDiagnosticKind::MovingLayerRedrawn {
            item: LayerItem::Text,
        },
    };
    for _ in 0..3 {
        runtime.step(RuntimeInput::Render(RenderEvent::Diagnostic(diagnostic)));
    }
    let reported = runtime.take_diagnostics();
    let [Diagnostic::Render(LocatedRender { at: Some(at), .. })] = reported[..] else {
        panic!("expected one located render diagnostic, got {reported:?}");
    };
    assert_eq!((at.file(), at.line()), (file!(), declared));
    assert!(reported[0].to_string().starts_with(&at.to_string()));
    assert!(runtime.take_diagnostics().is_empty());
}
