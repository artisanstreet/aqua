use std::cell::RefCell;
use std::rc::Rc;

use aqua_reactive::Runtime;

#[test]
fn replacing_an_effect_during_its_own_flush_keeps_the_new_subscription() {
    let runtime = Runtime::new();
    runtime.set_auto_flush(false);
    let owner = runtime.create_scope();
    let (input, write) = owner.signal(1);
    let old = owner.child();
    let (stale, write_stale) = old.signal(10);
    let observed = Rc::new(RefCell::new(Vec::new()));
    let values = observed.clone();
    let dispose = old.clone();
    let _first = old.effect1(&input, move |_| {
        dispose.clone().dispose();
        let received = values.clone();
        let _replacement = owner.effect1(&input, move |value| received.borrow_mut().push(value));
        let (fresh, _) = owner.signal(20);
        assert_eq!(stale.try_version(), None);
        assert!(write_stale.try_set(99).is_err());
        assert_eq!(fresh.get(), 20);
    });

    runtime.flush();
    write.set(2);
    runtime.flush();
    assert_eq!(stale.try_get(), None);
    assert_eq!(*observed.borrow(), [1, 2]);
}
