use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use aqua_protocol::WakeCause;
use web_time::Instant;

const REPORT_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RunCause {
    pub arrived: bool,
    pub forced: bool,
    pub trim: bool,
    pub repaint: bool,
    pub wake: Option<WakeCause>,
    pub inbox: bool,
    pub feedback: bool,
    pub visibility: bool,
    pub framed: bool,
    pub presented: bool,
}

struct Ledger {
    window: Instant,
    baseline: [u64; 3],
    runs: HashMap<RunCause, u32>,
}

thread_local! {
    static LEDGER: RefCell<Option<Ledger>> = const { RefCell::new(None) };
}

pub fn enabled() -> bool {
    use std::sync::OnceLock;
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        crate::switches::var_os("AQUA_WAKE_STATS").is_some_and(|value| value == "1")
    })
}

fn wake_name(cause: WakeCause) -> String {
    match cause {
        WakeCause::FirstFrame => "wake:first-frame".to_owned(),
        WakeCause::Track { track, node: None } => format!("wake:{track:?}"),
        WakeCause::Track {
            track,
            node: Some(node),
        } => format!("wake:{track:?}@{node:?}"),
    }
}

fn flags(cause: &RunCause) -> String {
    let named = |set: bool, name: &str| set.then(|| name.to_owned());
    [
        named(cause.arrived, "arrived"),
        named(cause.forced, "forced"),
        named(cause.trim, "trim"),
        named(cause.repaint, "repaint"),
        cause.wake.map(wake_name),
        named(cause.inbox, "inbox"),
        named(cause.feedback, "feedback"),
        named(cause.visibility, "visibility"),
        named(cause.framed, "framed"),
        named(cause.presented, "presented"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("+")
}

pub fn record(cause: RunCause, totals: [u64; 3]) {
    if !enabled() {
        return;
    }
    LEDGER.with(|cell| {
        let mut slot = cell.borrow_mut();
        let ledger = slot.get_or_insert_with(|| Ledger {
            window: Instant::now(),
            baseline: totals,
            runs: HashMap::new(),
        });
        *ledger.runs.entry(cause).or_default() += 1;
        let elapsed = ledger.window.elapsed();
        if elapsed < REPORT_INTERVAL {
            return;
        }
        let secs = elapsed.as_secs_f64();
        let mut causes: Vec<String> = ledger
            .runs
            .iter()
            .map(|(cause, count)| format!("{}={:.1}", flags(cause), f64::from(*count) / secs))
            .collect();
        causes.sort_unstable();
        eprintln!("aqua-render-runs: secs={secs:.2} [{}]", causes.join(" "));
        let [full, partial, culled] = [0, 1, 2].map(|i| totals[i] - ledger.baseline[i]);
        eprintln!("aqua-render-damage: full={full} partial={partial} culled_commands={culled}");
        ledger.baseline = totals;
        ledger.runs.clear();
        ledger.window = Instant::now();
    });
}
