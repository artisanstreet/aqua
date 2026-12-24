use aqua::{AppCtx, Application, Aqua, AquaConfig, Instant};
use aqua_core::{InputEvent, Point, PointerDetail, PointerEvent, PointerKind, ScrollDelta};
use aqua_protocol::geometry::{AquaWindowId, LogicalSize};
use aqua_protocol::window::{ObservedWindowState, WindowError, WindowEvent, WindowRequest};

#[derive(Default)]
struct Probe {
    zoom_on_key: Option<f64>,
    observed: Option<(LogicalSize, f64)>,
    pointer: Option<Point>,
    scroll: Option<(Point, ScrollDelta)>,
    refused: Vec<WindowError>,
}

impl Application for Probe {
    fn on_window_event(&mut self, ctx: &mut AppCtx, id: AquaWindowId, _: &WindowEvent) {
        self.observed = ctx
            .window_state(id)
            .map(|window| (window.inner_size, window.scale_factor));
    }

    fn on_input(&mut self, ctx: &mut AppCtx, id: AquaWindowId, event: &InputEvent) {
        match event {
            InputEvent::KeyDown(_) => {
                if let Some(factor) = self.zoom_on_key {
                    ctx.request_window(WindowRequest::SetZoom(id, factor))
                        .expect("the window takes requests");
                }
            }
            InputEvent::PointerMove(pointer) => self.pointer = Some(pointer.position),
            InputEvent::Scroll { at, delta, .. } => self.scroll = Some((*at, *delta)),
            _ => {}
        }
    }

    fn on_window_request_error(&mut self, _: &WindowRequest, error: &WindowError) {
        self.refused.push(error.clone());
    }

    fn build_scene(&mut self, _: &ObservedWindowState, _: Instant) -> Option<Instant> {
        None
    }
}

fn zoom(aqua: &mut Aqua, probe: &mut Probe, id: AquaWindowId, factor: f64) {
    probe.zoom_on_key = Some(factor);
    aqua.dispatch_input(
        probe,
        id,
        &InputEvent::KeyDown(aqua_core::KeyEvent {
            key: aqua_core::Key::Char('='),
            modifiers: aqua_core::Modifiers::CONTROL,
            repeat: false,
        }),
    );
    aqua.dispatch_window_requests(probe);
}

fn pointer_at(x: f32, y: f32) -> InputEvent {
    InputEvent::PointerMove(PointerEvent {
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(x, y),
        buttons: 0,
        detail: PointerDetail::NOT_REPORTED,
    })
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 1e-6
}

fn assert_observed(probe: &Probe, width: f64, height: f64, scale: f64) {
    let (size, observed_scale) = probe.observed.expect("the app saw the window change");
    assert!(
        close(size.width, width) && close(size.height, height) && close(observed_scale, scale),
        "expected {width}x{height} at {scale}, saw {}x{} at {observed_scale}",
        size.width,
        size.height,
    );
}

#[test]
fn zooming_a_window_shrinks_its_logical_size_and_pointer_positions_but_keeps_wheel_notches() {
    let mut aqua = Aqua::new(AquaConfig::default()).expect("the headless runtime starts");
    let id = AquaWindowId::new(1).expect("a non-zero window id");
    aqua.add_headless_window(ObservedWindowState {
        id,
        title: String::new(),
        inner_size: LogicalSize::new(400.0, 300.0),
        scale_factor: 2.0,
        zoom: 1.0,
        focused: true,
        visible: true,
        occluded: false,
        maximized: false,
        fullscreen: false,
    });
    let mut probe = Probe::default();

    zoom(&mut aqua, &mut probe, id, 1.25);
    assert_observed(&probe, 320.0, 240.0, 2.5);
    let observed = aqua.observed(id).expect("the window is still open");
    assert!(close(observed.zoom, 1.25), "the window reports its zoom");

    aqua.dispatch_input(&mut probe, id, &pointer_at(100.0, 50.0));
    assert_eq!(probe.pointer, Some(Point::new(80.0, 40.0)));

    aqua.dispatch_input(
        &mut probe,
        id,
        &InputEvent::Scroll {
            at: Point::new(250.0, 125.0),
            delta: ScrollDelta::Pixels { x: 0.0, y: 16.0 },
            phase: aqua_core::ScrollPhase::NotReported,
            source: aqua_core::ScrollSource::Wheel,
        },
    );
    assert_eq!(
        probe.scroll,
        Some((
            Point::new(200.0, 100.0),
            ScrollDelta::Pixels { x: 0.0, y: 16.0 }
        ))
    );

    aqua.dispatch_window_event(
        &mut probe,
        id,
        &WindowEvent::Resized(id, LogicalSize::new(500.0, 400.0)),
    );
    assert_observed(&probe, 400.0, 320.0, 2.5);

    zoom(&mut aqua, &mut probe, id, 1.0);
    assert_observed(&probe, 500.0, 400.0, 2.0);
    aqua.dispatch_input(&mut probe, id, &pointer_at(100.0, 50.0));
    assert_eq!(probe.pointer, Some(Point::new(100.0, 50.0)));
}

#[test]
fn a_zoom_that_is_not_a_positive_factor_is_refused_and_leaves_the_window_alone() {
    let mut aqua = Aqua::new(AquaConfig::default()).expect("the headless runtime starts");
    let id = AquaWindowId::new(1).expect("a non-zero window id");
    aqua.add_headless_window(ObservedWindowState {
        id,
        title: String::new(),
        inner_size: LogicalSize::new(400.0, 300.0),
        scale_factor: 1.0,
        zoom: 1.0,
        focused: true,
        visible: true,
        occluded: false,
        maximized: false,
        fullscreen: false,
    });
    let mut probe = Probe::default();

    zoom(&mut aqua, &mut probe, id, 0.0);
    assert_eq!(probe.refused, vec![WindowError::InvalidZoom]);
    aqua.dispatch_input(&mut probe, id, &pointer_at(100.0, 50.0));
    assert_eq!(probe.pointer, Some(Point::new(100.0, 50.0)));
}
