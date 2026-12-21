#[path = "../../../src/web/notifications/active.rs"]
mod active;

use std::rc::Rc;

use active::Active;

#[test]
fn replacing_a_notification_releases_old_listeners_and_ignores_a_late_close() {
    let mut live = Active::new();
    let first = Rc::new(());
    let second = Rc::new(());
    let mut deliveries = Vec::new();
    for listener in [&first, &second] {
        live.replace("build", |delivery| {
            deliveries.push(delivery);
            Ok::<_, ()>(listener.clone())
        })
        .unwrap();
    }
    assert_eq!(Rc::strong_count(&first), 1);
    live.finish(&deliveries[0]);
    assert_eq!(Rc::strong_count(&second), 2);
    assert!(live.replace("build", |_| Err(())).is_err());
    assert_eq!(Rc::strong_count(&second), 2);
    live.finish(&deliveries[1]);
    assert_eq!(Rc::strong_count(&second), 1);
}
