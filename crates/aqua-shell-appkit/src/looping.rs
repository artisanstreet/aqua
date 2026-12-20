use aqua_shell::{Handler, ShellError};
use aqua_shell_apple::looping::{self, Platform};
use objc2_app_kit::{NSEventTrackingRunLoopMode, NSModalPanelRunLoopMode};
use objc2_core_foundation::{CFRunLoop, CFRunLoopMode};
use objc2_foundation::{MainThreadMarker, NSString};

pub(crate) use aqua_shell_apple::looping::{
    callback_done, emit, in_turn, now, quit, running, schedule, Waker,
};

pub(crate) fn install(_mtm: MainThreadMarker) {
    let main = CFRunLoop::main().expect("invariant: the process has a main run loop");
    for mode in unsafe { [NSEventTrackingRunLoopMode, NSModalPanelRunLoopMode] } {
        let bridged: &CFRunLoopMode =
            unsafe { &*(mode as *const NSString).cast::<CFRunLoopMode>() };
        main.add_common_mode(Some(bridged));
    }
    looping::install(Platform {
        redraw_pending: crate::state::redraw_pending,
        take_redraws: crate::state::take_redraws,
        stop: || {
            crate::app::stop(
                MainThreadMarker::new().expect("invariant: the loop runs on the main thread"),
            );
        },
    });
}

pub fn run<H: Handler>(handler: H) -> Result<(), ShellError> {
    let Some(mtm) = MainThreadMarker::new() else {
        return Err(ShellError::AppKit(
            "NSApplication.run",
            "the AppKit loop must run on the main thread".into(),
        ));
    };
    crate::app::ensure(mtm);
    looping::begin(Box::new(handler))?;
    crate::app::run(mtm);
    looping::finish();
    Ok(())
}
