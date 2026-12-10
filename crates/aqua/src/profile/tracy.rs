use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use aqua_protocol::probe::{Event, Metric, Phase};
use tracy_client::{
    span_location, Client, FrameName, PlotConfiguration, PlotFormat, PlotName, Span, SpanLocation,
};

use super::recorder::Role;
use super::totals::{FrameKey, Ledger, METRICS};

struct Thread {
    open: Vec<(Phase, Span)>,
    ledger: Ledger,
}

thread_local! {
    static THREAD: RefCell<Thread> = RefCell::new(Thread {
        open: Vec::new(),
        ledger: Ledger::default(),
    });
}

struct Series {
    frame: FrameName,
    plots: [PlotName; METRICS],
}

static SERIES: LazyLock<Mutex<HashMap<FrameKey, Series>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn series((role, window): FrameKey) -> (FrameName, [PlotName; METRICS]) {
    let mut all = SERIES.lock().unwrap_or_else(PoisonError::into_inner);
    let found = all.entry((role, window)).or_insert_with(|| {
        let label = format!("{} {window}", role.name());
        Series {
            frame: FrameName::new_leak(label.clone()),
            plots: Metric::ALL
                .map(|metric| PlotName::new_leak(format!("aqua.{} {label}", metric.name()))),
        }
    });
    (found.frame, found.plots)
}

static NAMED_PLOTS: LazyLock<Mutex<HashMap<String, PlotName>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) fn plot_bytes(name: &str, bytes: u64) {
    plot_named(name, PlotFormat::Memory, bytes as f64);
}

pub(super) fn plot_count(name: &str, count: u64) {
    plot_named(name, PlotFormat::Number, count as f64);
}

fn plot_named(name: &str, format: PlotFormat, value: f64) {
    if let (Some(client), true) = (Client::running(), connected()) {
        let mut plots = NAMED_PLOTS.lock().unwrap_or_else(PoisonError::into_inner);
        let plot = match plots.get(name) {
            Some(plot) => *plot,
            None => {
                let plot = PlotName::new_leak(name.to_owned());
                client.plot_config(plot, PlotConfiguration::default().format(format));
                plots.insert(name.to_owned(), plot);
                plot
            }
        };
        drop(plots);
        client.plot(plot, value);
    }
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
    THREAD.with(|thread| {
        let mut thread = thread.borrow_mut();
        match event {
            Event::Enter(phase) => {
                let span = client.span(location(phase), 0);
                thread.open.push((phase, span));
            }
            Event::Exit(phase) => {
                if let Some(at) = thread.open.iter().rposition(|(open, _)| *open == phase) {
                    thread.open.remove(at);
                }
            }
            Event::Count(metric, value) if connected() => thread.ledger.add(metric, value),
            Event::Count(..) => {}
        }
    });
}

pub(super) fn begin_frame(role: Role, window: u64) {
    if Client::running().is_none() {
        return;
    }
    THREAD.with(|thread| thread.borrow_mut().ledger.begin(role, window));
}

pub(super) fn framed() {
    THREAD.with(|thread| thread.borrow_mut().ledger.framed());
}

pub(super) fn end_frame(role: Role) {
    let Some(client) = Client::running() else {
        return;
    };
    let finished = THREAD.with(|thread| {
        let mut thread = thread.borrow_mut();
        match connected() {
            true => thread.ledger.end(role),
            false => {
                thread.ledger.discard();
                None
            }
        }
    });
    if let Some((key, totals)) = finished {
        let (frame, plots) = series(key);
        for (metric, total) in totals {
            client.plot(plots[metric.index()], total as f64);
        }
        client.secondary_frame_mark(frame);
    }
}

pub(super) fn message(text: &str) {
    if let (Some(client), true) = (Client::running(), connected()) {
        client.message(super::bounded(text), 0);
    }
}
