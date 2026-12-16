use std::cell::RefCell;
use std::rc::Rc;

use aqua_reactive::{GraphError, Runtime};

struct DropSpy(Rc<RefCell<usize>>);

impl Drop for DropSpy {
    fn drop(&mut self) {
        *self.0.borrow_mut() += 1;
    }
}

impl Clone for DropSpy {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

#[test]
fn scope_disposal_frees_members_and_runs_cleanups_lifo() {
    let rt = Runtime::new();
    let scope = rt.create_scope();
    let order = Rc::new(RefCell::new(Vec::new()));
    let o1 = order.clone();
    let o2 = order.clone();
    scope.on_cleanup(move || o1.borrow_mut().push("first"));
    scope.on_cleanup(move || o2.borrow_mut().push("second"));

    let drops = Rc::new(RefCell::new(0usize));
    let (s, _) = scope.signal(DropSpy(drops.clone()));
    let d = scope.derive1(&s, |spy| *spy.0.borrow());
    let _e = scope.subscribe(&d, |_| {});
    assert!(rt.stats().sources > 0);
    let baseline = rt.stats();
    let drops_before = *drops.borrow(); // temporaries from setup already gone

    scope.dispose();
    assert_eq!(*order.borrow(), vec!["second", "first"]);
    let stats = rt.stats();
    assert_eq!(stats.sources, baseline.sources - 1);
    assert_eq!(stats.derived, 0);
    assert_eq!(stats.effects, 0);
    assert_eq!(stats.edges, 0);
    assert_eq!(stats.queued_effects, 0);
    assert_eq!(*drops.borrow() - drops_before, 1);
}

#[test]
fn child_dispose_detaches_from_source_without_killing_it() {
    let rt = Runtime::new();
    let root = rt.create_scope();
    let (a, set_a) = root.signal(1i32);
    let child = root.child();
    let b = child.derive1(&a, |v| v + 1);
    assert_eq!(b.get(), 2);

    child.dispose();
    let stats = rt.stats();
    assert_eq!(stats.sources, 1);
    assert_eq!(stats.derived, 0);
    assert_eq!(stats.edges, 0);
    set_a.set(10);
    assert_eq!(a.get(), 10);
}

#[test]
fn disposing_source_cascades_to_declared_dependents() {
    let rt = Runtime::new();
    let root = rt.create_scope();
    let (a, _) = root.signal(1i32);
    let child = root.child();
    let b = child.derive1(&a, |v| v + 1);
    assert_eq!(b.get(), 2);

    root.dispose();
    assert!(b.try_get().is_none());
    let stats = rt.stats();
    assert_eq!(
        (stats.sources, stats.derived, stats.edges, stats.live_scopes),
        (0, 0, 0, 0)
    );
}

#[test]
fn stale_handles_are_diagnosed_not_aliased() {
    let rt = Runtime::new();
    let scope = rt.create_scope();
    let (r, w) = scope.signal(1i32);
    scope.dispose();
    assert!(!r.is_live());
    assert!(r.try_get().is_none());
    assert!(matches!(w.try_set(2), Err(GraphError::Disposed(_))));
}

#[test]
fn runtime_drop_invalidates_handles_and_frees_graph() {
    let drops = Rc::new(RefCell::new(0usize));
    let (r, w, eff, rt) = {
        let rt = Runtime::new();
        let scope = rt.create_scope();
        let (r, w) = scope.signal(DropSpy(drops.clone()));
        let d = scope.derive1(&r, |spy| *spy.0.borrow());
        let e = scope.subscribe(&d, |_| {});
        (r, w, e, rt)
    };
    assert!(r.try_get().is_some());
    let drops_before = *drops.borrow();
    drop(rt);
    assert!(r.try_get().is_none());
    assert!(matches!(
        w.try_set(DropSpy(drops.clone())),
        Err(GraphError::RuntimeDropped)
    ));
    assert!(!eff.is_live());
    assert_eq!(*drops.borrow() - drops_before, 2);
}

#[test]
fn derived_unsubscribe_on_scope_dispose() {
    let rt = Runtime::new();
    rt.set_auto_flush(false);
    let root = rt.create_scope();
    let (a, set_a) = root.signal(0i32);
    let child = root.child();
    let runs = Rc::new(RefCell::new(0usize));
    let runs_clone = runs.clone();
    let _e = child.effect1(&a, move |_| {
        *runs_clone.borrow_mut() += 1;
    });
    rt.flush();
    assert_eq!(*runs.borrow(), 1);
    child.dispose();
    set_a.set(1);
    rt.flush();
    assert_eq!(*runs.borrow(), 1);
    assert_eq!(rt.pending(), 0);
    let stats = rt.stats();
    assert_eq!(stats.effects, 0);
    assert_eq!(stats.edges, 0);
}

#[test]
fn cleanup_runs_exactly_once_across_double_dispose() {
    use std::cell::RefCell;
    use std::rc::Rc;
    let rt = Runtime::new();
    let scope = rt.create_scope();
    let scope2 = scope.clone();
    let count = Rc::new(RefCell::new(0usize));
    let count_clone = count.clone();
    scope.on_cleanup(move || {
        *count_clone.borrow_mut() += 1;
    });
    scope.dispose();
    assert_eq!(*count.borrow(), 1);
    scope2.dispose();
    assert_eq!(*count.borrow(), 1);
}

#[test]
fn cleanup_executes_outside_graph_borrows() {
    use std::cell::RefCell;
    use std::rc::Rc;
    let rt = Runtime::new();
    let rt_cleanup = rt.clone();
    let scope = rt.create_scope();
    let (_, dead_w) = scope.signal(1i32);
    let probed = Rc::new(RefCell::new(false));
    let probed_clone = probed.clone();
    scope.on_cleanup(move || {
        let _ = rt_cleanup.stats();
        let _ = rt_cleanup.flush();
        let err = dead_w.try_set(2).err();
        assert!(matches!(err, Some(GraphError::Disposed(_))));
        *probed_clone.borrow_mut() = true;
    });
    scope.dispose();
    assert!(*probed.borrow());
}

#[test]
fn runtime_drop_without_scope_dispose_runs_no_cleanups() {
    use std::cell::RefCell;
    use std::rc::Rc;
    let drops = Rc::new(RefCell::new(0usize));
    let fired = Rc::new(RefCell::new(0usize));
    {
        let rt = Runtime::new();
        let scope = rt.create_scope();
        scope.signal(DropSpy(drops.clone()));
        let fired_clone = fired.clone();
        scope.on_cleanup(move || {
            *fired_clone.borrow_mut() += 1;
        });
        drop(rt);
        assert_eq!(*fired.borrow(), 0);
        drop(scope);
    }
    assert_eq!(*drops.borrow(), 1);
    assert_eq!(*fired.borrow(), 0);
}

#[test]
fn create_dispose_churn_returns_to_baseline() {
    let rt = Runtime::new();
    let root = rt.create_scope();
    let (shared, _) = root.signal(0i32);
    let baseline = rt.stats();
    for i in 0..500 {
        let child = root.child();
        let (local, set_local) = child.signal(i);
        let d = child.derive_tuple((shared, local), |(s, l)| s + l);
        let _e = child.subscribe(&d, |_| {});
        set_local.set(i + 1);
        assert_eq!(d.get(), i + 1);
        child.dispose();
    }
    let stats = rt.stats();
    assert_eq!(stats.sources, baseline.sources);
    assert_eq!(stats.derived, baseline.derived);
    assert_eq!(stats.effects, baseline.effects);
    assert_eq!(stats.edges, baseline.edges);
    assert_eq!(stats.live_scopes, baseline.live_scopes);
    assert_eq!(stats.queued_effects, 0);
}

#[test]
fn high_fanout_mount_and_individual_disposal_returns_to_baseline() {
    const FANOUT: usize = 2_000;

    let rt = Runtime::new();
    rt.set_flush_limit(FANOUT + 1);
    let root = rt.create_scope();
    let (shared, set_shared) = root.signal(0i32);
    let baseline = rt.stats();

    let hits = Rc::new(RefCell::new(0usize));
    let mut children = Vec::with_capacity(FANOUT);
    for i in 0..FANOUT {
        let child = root.child();
        let derived = child.derive1(&shared, move |v| v + i as i32);
        let hits_clone = hits.clone();
        let _sub = child.subscribe(&derived, move |_| {
            *hits_clone.borrow_mut() += 1;
        });
        children.push((child, derived));
    }

    let mounted = rt.stats();
    assert_eq!(mounted.sources, baseline.sources);
    assert_eq!(mounted.derived, FANOUT);
    assert_eq!(mounted.effects, FANOUT);
    assert_eq!(mounted.edges, FANOUT * 2);
    assert_eq!(mounted.live_scopes, baseline.live_scopes + FANOUT);

    *hits.borrow_mut() = 0;
    set_shared.set(1);
    assert_eq!(*hits.borrow(), FANOUT);

    // Dispose every other child individually (exercises swap_remove in indexed mode).
    let mut survivors = Vec::with_capacity(FANOUT / 2);
    for (idx, (child, derived)) in children.into_iter().enumerate() {
        if idx % 2 == 0 {
            child.dispose();
            assert!(derived.try_get().is_none());
        } else {
            survivors.push((idx, child, derived));
        }
    }

    *hits.borrow_mut() = 0;
    set_shared.set(2);
    assert_eq!(*hits.borrow(), FANOUT / 2);
    for (idx, _, derived) in &survivors {
        assert_eq!(derived.get(), 2 + *idx as i32);
    }

    // Dispose the remaining survivors in reverse order.
    for (_, child, _) in survivors.into_iter().rev() {
        child.dispose();
    }

    let stats = rt.stats();
    assert_eq!(stats.sources, baseline.sources);
    assert_eq!(stats.derived, baseline.derived);
    assert_eq!(stats.effects, baseline.effects);
    assert_eq!(stats.edges, baseline.edges);
    assert_eq!(stats.live_scopes, baseline.live_scopes);
    assert_eq!(stats.queued_effects, 0);

    *hits.borrow_mut() = 0;
    set_shared.set(3);
    assert_eq!(*hits.borrow(), 0);
}

#[test]
fn removing_a_sibling_preserves_child_cleanup_order() {
    let rt = Runtime::new();
    let parent = rt.create_scope();
    let first = parent.child();
    let order = Rc::new(RefCell::new(Vec::new()));
    for index in 1..5 {
        let output = order.clone();
        parent
            .child()
            .on_cleanup(move || output.borrow_mut().push(index));
    }
    first.dispose();
    parent.dispose();
    assert_eq!(*order.borrow(), [1, 2, 3, 4]);
}
