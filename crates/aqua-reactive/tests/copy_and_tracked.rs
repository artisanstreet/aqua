use aqua_reactive::{EffectHandle, ReadSignal, Runtime, Stored, Tracked, WriteSignal};

fn assert_copy<T: Copy>() {}

#[test]
fn reactive_handles_are_copy() {
    assert_copy::<ReadSignal<String>>();
    assert_copy::<WriteSignal<String>>();
    assert_copy::<Stored<Vec<u8>>>();
    assert_copy::<EffectHandle>();
    assert_copy::<Tracked<String>>();

    let rt = Runtime::new();
    let scope = rt.create_scope();
    let (count, set_count) = scope.signal(0u32);
    let mut closures: Vec<Box<dyn Fn()>> = Vec::new();
    for _ in 0..3 {
        closures.push(Box::new(move || {
            set_count.set(count.get() + 1);
        }));
    }
    for f in closures {
        f();
    }
    assert_eq!(count.get(), 3);
}

#[test]
fn stored_state_updates_and_disposes_with_scope() {
    let rt = Runtime::new();
    let parent = rt.create_scope();
    let child = parent.child();
    let draft = child.stored(String::from("hello"));
    assert!(draft.is_live());
    draft.update(|s| s.push_str(" world"));
    assert_eq!(draft.get(), "hello world");
    child.dispose();
    assert!(!draft.is_live());
    assert_eq!(draft.try_get(), None);
}

#[test]
fn derive_tracked_and_effect_tracked_are_glitch_free() {
    let rt = Runtime::new();
    let scope = rt.create_scope();
    let (a, set_a) = scope.signal(2i32);
    let (b, set_b) = scope.signal(3i32);
    let doubled = scope.derive_tracked(|deps| {
        let a = deps.track(a);
        move || a.get() * 2
    });
    let sum = scope.derive_tracked(|deps| {
        let a = deps.track(a);
        let b = deps.track(b);
        let doubled = deps.track(doubled);
        move || a.get() + b.get() + doubled.get()
    });
    let log = scope.stored(Vec::<i32>::new());
    let _eff = scope.effect_tracked(|deps| {
        let sum = deps.track(sum);
        move || log.update(|v| v.push(sum.get()))
    });
    assert_eq!(sum.get(), 9);
    assert_eq!(log.get(), vec![9]);

    set_a.set(5);
    assert_eq!(sum.get(), 18);
    assert_eq!(log.get(), vec![9, 18]);

    set_b.set(10);
    assert_eq!(sum.get(), 25);
    assert_eq!(log.get(), vec![9, 18, 25]);
}

#[test]
#[should_panic(expected = "different Runtimes")]
fn deps_track_rejects_foreign_runtime() {
    let rt1 = Runtime::new();
    let rt2 = Runtime::new();
    let s1 = rt1.create_scope();
    let s2 = rt2.create_scope();
    let (foreign, _) = s2.signal(1);
    let _ = s1.derive_tracked(|deps| {
        let f = deps.track(foreign);
        move || f.get()
    });
}
