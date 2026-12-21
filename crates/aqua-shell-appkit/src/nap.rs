use crate::model::activity::{Activity, Step, QUIET};
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_foundation::{ns_string, NSActivityOptions, NSProcessInfo};
use std::cell::{Cell, RefCell};
use std::time::Duration;

type Token = Retained<ProtocolObject<dyn NSObjectProtocol>>;

thread_local! {
    static ACTIVITY: Cell<Activity> = const { Cell::new(Activity::Asleep) };
    static TOKEN: RefCell<Option<Token>> = const { RefCell::new(None) };
}

fn check_in(delay: Duration) {
    let when =
        DispatchTime::try_from(delay).expect("invariant: activity checks fit in a dispatch time");
    DispatchQueue::main()
        .after(when, || {
            follow(Activity::checked);
        })
        .expect("invariant: the main queue accepts delayed work");
}

fn follow(change: impl FnOnce(Activity, aqua_protocol::Instant) -> (Activity, Step)) {
    let (next, step) = change(ACTIVITY.get(), crate::looping::now());
    ACTIVITY.set(next);
    match step {
        Step::Keep => {}
        Step::Begin => {
            let token = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
                NSActivityOptions::UserInitiatedAllowingIdleSystemSleep
                    | NSActivityOptions::LatencyCritical,
                ns_string!("Aqua is animating"),
            );
            TOKEN.set(Some(token));
            check_in(QUIET);
        }
        Step::CheckIn(delay) => check_in(delay),
        Step::End => {
            if let Some(token) = TOKEN.take() {
                unsafe { NSProcessInfo::processInfo().endActivity(&token) };
            }
        }
    }
}

pub(crate) fn turned() {
    follow(Activity::turned);
}

#[cfg(feature = "testing")]
pub(crate) fn opted_out() -> bool {
    TOKEN.with_borrow(Option::is_some)
}
