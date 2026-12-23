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
    assert_eq!(effect_at.line(), write.at.line());
    assert!([to_right, to_left].contains(&effect_at.line()));
    assert_eq!(effect_at.file(), file!());
    assert_eq!(write.type_name, "u32");
    assert!(rt.take_diagnostics().is_empty());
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
    set_count.set(3);
    assert_eq!(rt.work().derives_run - before.derives_run, 1);
    assert_eq!(rt.work().effects_run - before.effects_run, 0);
    set_count.set(4);
    assert_eq!(rt.work().derives_run - before.derives_run, 3);
    assert_eq!(rt.work().effects_run - before.effects_run, 1);
    let write = rt.last_write().expect("a signal was written");
    assert_eq!(write.at.line(), line!() - 4);
}
