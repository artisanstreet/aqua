pub(crate) mod platform;

pub use platform::shell::capability::{material_capability, query_preferences};

#[cfg(target_os = "macos")]
mod attach_appkit;
#[cfg(target_os = "ios")]
mod attach_uikit;
#[cfg(target_os = "linux")]
mod attach_wayland;
#[cfg(windows)]
mod attach_win32;
#[cfg(any(windows, target_os = "linux", target_vendor = "apple"))]
pub(crate) mod gpu;
#[cfg(windows)]
mod hook;
#[cfg(any(windows, target_os = "linux", target_vendor = "apple"))]
mod inspector;
#[cfg(any(windows, target_os = "linux", target_vendor = "apple"))]
mod looping;
#[cfg(windows)]
mod overlay;
#[cfg(target_os = "linux")]
mod pacer;
#[cfg(target_vendor = "apple")]
mod pacer_apple;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
mod popups;
#[cfg(windows)]
mod priority;
#[cfg(any(windows, target_os = "linux", target_vendor = "apple"))]
mod wakes;
#[cfg(windows)]
mod window;
#[cfg(target_os = "macos")]
mod window_appkit;
#[cfg(target_os = "ios")]
mod window_uikit;
#[cfg(target_os = "linux")]
mod window_wayland;

#[cfg(any(windows, target_os = "linux", target_vendor = "apple"))]
pub use looping::run;
#[cfg(windows)]
pub use priority::{opt_out_of_throttling, raise_thread_priority};

#[cfg(not(windows))]
pub fn opt_out_of_throttling() {}

#[cfg(target_vendor = "apple")]
pub fn raise_thread_priority() {
    unsafe extern "C" {
        fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
    }
    const QOS_CLASS_USER_INTERACTIVE: u32 = 0x21;
    unsafe {
        pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0);
    }
}

#[cfg(target_os = "linux")]
pub fn raise_thread_priority() {
    unsafe extern "C" {
        fn setpriority(which: i32, who: u32, prio: i32) -> i32;
    }
    const PRIO_PROCESS: i32 = 0;
    unsafe {
        setpriority(PRIO_PROCESS, 0, -5);
    }
}

#[cfg(not(any(windows, target_vendor = "apple", target_os = "linux")))]
pub fn raise_thread_priority() {}

#[cfg(target_vendor = "apple")]
pub fn autorelease_scope<R>(body: impl FnOnce() -> R) -> R {
    objc2::rc::autoreleasepool(|_| body())
}

#[cfg(not(target_vendor = "apple"))]
pub fn autorelease_scope<R>(body: impl FnOnce() -> R) -> R {
    body()
}

#[cfg(any(windows, target_os = "linux", target_vendor = "apple"))]
pub fn prewarm_gpu() {
    gpu::prewarm();
}

#[cfg(any(windows, target_os = "linux", target_vendor = "apple"))]
pub fn startup_mark(label: &str) {
    gpu::startup_mark(label);
}

#[cfg(not(any(windows, target_os = "linux", target_vendor = "apple")))]
pub fn startup_mark(_label: &str) {}

#[cfg(not(any(windows, target_os = "linux", target_vendor = "apple")))]
pub fn prewarm_gpu() {}

#[cfg(not(any(windows, target_os = "linux", target_vendor = "apple")))]
pub fn run(
    _aqua: crate::runtime::Aqua,
    _app: impl crate::runtime::Application + 'static,
) -> Result<(), String> {
    Err("the native host runs on Windows, Linux, macOS and iOS only".into())
}
