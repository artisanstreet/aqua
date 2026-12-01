use std::cell::RefCell;
use std::sync::OnceLock;

use aqua_protocol::probe::{Event, Metric, Phase};
use tracy_client::{span_location, Client, PlotName, Span, SpanLocation};

use super::recorder::Role;

const METRICS: usize = Metric::ALL.len();

thread_local! {
    static OPEN: RefCell<Vec<Span>> = const { RefCell::new(Vec::new()) };
}

static PLOTS: OnceLock<[PlotName; METRICS]> = OnceLock::new();

fn plot_name(metric: Metric) -> PlotName {
    PLOTS.get_or_init(|| Metric::ALL.map(|metric| PlotName::new_leak(format!("aqua.{}", metric.name()))))
        [metric.index()]
}

fn location(phase: Phase) -> &'static SpanLocation {
    match phase {
        Phase::Input => span_location!("aqua.input"),
        Phase::Reactive => span_location!("aqua.reactive"),
        Phase::Build => span_location!("aqua.build"),
        Phase::Layout => span_location!("aqua.layout"),
        Phase::Text => span_location!("aqua.text"),
        Phase::Lower => span_location!("aqua.lower"),
        Phase::Upload => span_location!("aqua.upload"),
        Phase::Plan => span_location!("aqua.plan"),
        Phase::Record => span_location!("aqua.record"),
        Phase::Submit => span_location!("aqua.submit"),
        Phase::Present => span_location!("aqua.present"),
        Phase::Wait => span_location!("aqua.wait"),
    }
}

pub(super) fn connected() -> bool {
    Client::is_connected()
}

pub(super) fn start() {
    Client::start();
}

pub(super) fn event(event: Event) {
    let Some(client) = Client::running() else {
        return;
    };
    match event {
        Event::Enter(phase) => {
            let span = client.span(location(phase), 0);
            let _ = OPEN.try_with(|open| open.borrow_mut().push(span));
        }
        Event::Exit(_) => {
            let _ = OPEN.try_with(|open| open.borrow_mut().pop());
        }
        Event::Count(metric, value) => client.plot(plot_name(metric), value as f64),
    }
}

pub(super) fn end_frame(role: Role) {
    let Some(client) = Client::running() else {
        return;
    };
    match role {
        Role::Render => client.frame_mark(),
        Role::App => client.secondary_frame_mark(tracy_client::frame_name!("app")),
    }
}

pub(super) fn note(text: &str) {
    if let Some(client) = Client::running() {
        client.message(text, 0);
    }
}
