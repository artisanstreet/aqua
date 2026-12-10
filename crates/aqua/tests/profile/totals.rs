use aqua::profile::totals::{FrameTotals, Ledger};
use aqua::profile::Role;
use aqua_protocol::probe::Metric;

#[test]
fn frame_totals_sum_each_metric_and_report_zero_once_it_goes_quiet() {
    let mut totals = FrameTotals::new();
    totals.add(Metric::UploadBytes, 4096);
    totals.add(Metric::UploadBytes, 1024);
    totals.add(Metric::Layouts, 1);
    assert_eq!(
        totals.finish().collect::<Vec<_>>(),
        [(Metric::Layouts, 1), (Metric::UploadBytes, 5120)]
    );
    totals.add(Metric::Layouts, 2);
    assert_eq!(
        totals.finish().take(1).collect::<Vec<_>>(),
        [(Metric::Layouts, 2)]
    );
    assert_eq!(
        totals.finish().collect::<Vec<_>>(),
        [(Metric::Layouts, 0), (Metric::UploadBytes, 0)]
    );
}

#[test]
fn work_from_a_frame_that_shows_nothing_waits_for_its_own_window() {
    let mut ledger = Ledger::default();
    ledger.begin(Role::Render, 1);
    ledger.add(Metric::UploadBytes, 2_000_000);
    assert_eq!(ledger.end(Role::Render), None);
    ledger.begin(Role::Render, 2);
    ledger.add(Metric::UploadBytes, 300);
    ledger.framed();
    assert_eq!(
        ledger.end(Role::Render),
        Some(((Role::Render, 2), vec![(Metric::UploadBytes, 300)]))
    );
    ledger.begin(Role::Render, 1);
    ledger.add(Metric::UploadBytes, 50);
    ledger.framed();
    assert_eq!(
        ledger.end(Role::Render),
        Some(((Role::Render, 1), vec![(Metric::UploadBytes, 2_000_050)]))
    );
    ledger.add(Metric::UploadBytes, 7);
    ledger.begin(Role::App, 1);
    ledger.framed();
    assert_eq!(ledger.end(Role::App), Some(((Role::App, 1), vec![])));
}

#[test]
fn a_frame_nested_inside_another_keeps_its_work_apart() {
    let mut ledger = Ledger::default();
    ledger.begin(Role::App, 5);
    ledger.add(Metric::Layouts, 1);
    ledger.begin(Role::Render, 5);
    ledger.add(Metric::UploadBytes, 10);
    ledger.framed();
    assert_eq!(
        ledger.end(Role::Render),
        Some(((Role::Render, 5), vec![(Metric::UploadBytes, 10)]))
    );
    assert_eq!(ledger.end(Role::Render), None);
    ledger.add(Metric::Layouts, 1);
    ledger.framed();
    assert_eq!(
        ledger.end(Role::App),
        Some(((Role::App, 5), vec![(Metric::Layouts, 2)]))
    );
}

#[test]
fn a_frame_nested_in_the_same_window_keeps_its_own_counts_and_mark() {
    let mut ledger = Ledger::default();
    ledger.begin(Role::App, 5);
    ledger.add(Metric::Layouts, 1);
    ledger.begin(Role::App, 5);
    ledger.add(Metric::Layouts, 2);
    ledger.framed();
    assert_eq!(
        ledger.end(Role::App),
        Some(((Role::App, 5), vec![(Metric::Layouts, 2)]))
    );
    assert_eq!(ledger.end(Role::App), None);
    ledger.begin(Role::App, 5);
    ledger.framed();
    assert_eq!(
        ledger.end(Role::App),
        Some(((Role::App, 5), vec![(Metric::Layouts, 1)]))
    );
}
