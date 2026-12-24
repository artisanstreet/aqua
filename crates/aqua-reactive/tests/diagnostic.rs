use std::cell::Cell;
use std::rc::Rc;

use aqua_reactive::{Change, GraphDiagnostic, Runtime};

#[test]
fn a_loop_between_effects_is_reported_with_the_effect_and_the_write_that_feed_it() {
    let rt = Runtime::new();
    rt.set_auto_flush(false);
    rt.set_flush_limit(20);
    let scope = rt.create_scope();
    let (left, set_left) = scope.signal(0u32);
    let (right, set_right) = scope.signal(0u32);
    let to_right = line!() + 1;
    scope.effect1(&left, move |value| set_right.set(value + 1));
    let to_left = line!() + 1;
    scope.effect1(&right, move |value| set_left.set(value + 1));
    assert!(rt.flush().truncated);
    let [GraphDiagnostic::EffectLoop { effect_at, write }] = rt.take_diagnostics()[..] else {
        panic!("the cut off flush reports one loop");
    };
    let mut places = [effect_at.line(), write.at.line()];
    places.sort_unstable();
    assert_eq!(places, [to_right, to_left]);
    assert_eq!(effect_at.file(), file!());
    assert_eq!(write.type_name, "u32");
    assert!(rt.take_diagnostics().is_empty());
}

#[test]
fn a_loop_is_charged_to_the_effect_that_feeds_itself_and_not_to_its_readers() {
    for readers in [5, 40] {
        let rt = Runtime::new();
        rt.set_auto_flush(false);
        rt.set_flush_limit(32);
        let scope = rt.create_scope();
        let (count, set_count) = scope.signal(0u32);
        let (log, set_log) = scope.signal(String::new());
        let looping = line!() + 1;
        scope.effect1(&count, move |value| {
            set_count.set(value + 1);
            set_log.set(value.to_string());
        });
        for _ in 0..readers {
            scope.effect1(&count, |_| {});
            scope.effect1(&log, |_| {});
        }
        let mut reported = Vec::new();
        for _ in 0..8 {
            assert!(rt.flush().truncated);
            reported.extend(rt.take_diagnostics());
        }
        assert!(!reported.is_empty(), "{readers} readers hid the loop");
        for diagnostic in reported {
            let GraphDiagnostic::EffectLoop { effect_at, write } = diagnostic else {
                panic!("expected a loop, got {diagnostic:?}");
            };
            assert_eq!(effect_at.line(), looping);
            assert_eq!((write.type_name, write.at.line()), ("u32", looping + 1));
        }
    }
}

#[test]
fn a_value_corrected_once_is_not_a_loop_when_the_flush_is_cut_off() {
    let rt = Runtime::new();
    rt.set_auto_flush(false);
    let scope = rt.create_scope();
    let (level, set_level) = scope.signal(9u32);
    scope.effect1(&level, move |value| {
        if value > 5 {
            set_level.set(5);
        }
    });
    for _ in 0..4 {
        scope.effect1(&level, |_| {});
    }
    rt.set_flush_limit(1);
    while rt.flush().truncated {}
    assert_eq!(level.get(), 5);
    assert!(rt.take_diagnostics().is_empty());
}

#[test]
fn a_flush_names_the_write_that_ran_an_effect() {
    let rt = Runtime::new();
    rt.set_auto_flush(false);
    let scope = rt.create_scope();
    let (shown, set_shown) = scope.signal(0u32);
    let (hidden, set_hidden) = scope.signal(0u64);
    let parity = scope.derive1(&hidden, |value| value % 2);
    scope.effect1(&shown, |_| {});
    scope.effect_tuple((shown, parity), |_| {});
    let created = rt.flush();
    assert_eq!((created.ran, created.cause), (2, None));

    set_hidden.set(2);
    let written = line!() + 1;
    set_shown.set(1);
    set_hidden.set(4);
    let report = rt.flush();
    let cause = report.cause.expect("a write ran the effects");
    assert_eq!((report.ran, cause.type_name), (2, "u32"));
    assert_eq!(cause.at.line(), written);

    set_hidden.set(6);
    assert_eq!(rt.flush().cause, None);
    scope.effect1(&shown, |_| {});
    let created = rt.flush();
    assert_eq!((created.ran, created.cause), (1, None));
}

#[test]
fn more_independent_effects_than_one_flush_runs_are_not_a_loop() {
    let rt = Runtime::new();
    rt.set_auto_flush(false);
    rt.set_flush_limit(10);
    let scope = rt.create_scope();
    let (source, _) = scope.signal(0u32);
    for _ in 0..25 {
        scope.effect1(&source, |_| {});
    }
    assert!(rt.flush().truncated);
    assert!(rt.take_diagnostics().is_empty());
}

#[test]
fn an_update_that_reports_no_change_wakes_nobody() {
    let rt = Runtime::new();
    let scope = rt.create_scope();
    let (ids, set_ids) = scope.signal(vec![1u32]);
    let runs = Rc::new(Cell::new(0));
    let seen = runs.clone();
    scope.effect1(&ids, move |_| seen.set(seen.get() + 1));
    let add = |id: u32| {
        set_ids.update(|ids| match ids.contains(&id) {
            true => Change::Same,
            false => {
                ids.push(id);
                Change::Changed
            }
        });
    };
    add(1);
    assert_eq!(runs.get(), 1);
    add(2);
    assert_eq!(runs.get(), 2);
    assert_eq!(ids.get(), vec![1, 2]);
}

#[test]
fn work_counts_the_computations_that_ran_and_not_the_ones_skipped() {
    let rt = Runtime::new();
    let scope = rt.create_scope();
    let (count, set_count) = scope.signal(1u32);
    let parity = scope.derive1(&count, |value| value % 2);
    let label = scope.derive1(&parity, |value| value.to_string());
    scope.effect1(&label, |_| {});
    let before = rt.work();
    assert_eq!((before.derives_run, before.effects_run), (2, 1));
    set_count.set(3);
    assert_eq!(rt.work().derives_run - before.derives_run, 1);
    assert_eq!(rt.work().effects_run - before.effects_run, 0);
    set_count.set(4);
    assert_eq!(rt.work().derives_run - before.derives_run, 3);
    assert_eq!(rt.work().effects_run - before.effects_run, 1);
}
