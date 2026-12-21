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
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod debug_panel;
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
pub const BOOSTED_NICE: i32 = -5;

#[cfg(target_os = "linux")]
#[derive(Debug, thiserror::Error)]
#[error("setpriority(PRIO_PROCESS, calling thread, {nice}) was refused: {source}")]
pub struct PriorityRefused {
    pub nice: i32,
    #[source]
    pub source: std::io::Error,
}

#[cfg(target_os = "linux")]
pub fn boost_calling_thread() -> Result<(), PriorityRefused> {
    unsafe extern "C" {
        fn setpriority(which: i32, who: u32, prio: i32) -> i32;
    }
    const PRIO_PROCESS: i32 = 0;
    match unsafe { setpriority(PRIO_PROCESS, 0, BOOSTED_NICE) } {
        0 => Ok(()),
        _ => Err(PriorityRefused {
            nice: BOOSTED_NICE,
            source: std::io::Error::last_os_error(),
        }),
    }
}

#[cfg(target_os = "linux")]
pub fn raise_thread_priority() {
    static REPORTED: std::sync::Once = std::sync::Once::new();
    if let Err(error) = boost_calling_thread() {
        REPORTED.call_once(|| {
            eprintln!(
                "aqua: thread {} keeps its scheduling priority: {error}; grant CAP_SYS_NICE or raise RLIMIT_NICE to allow the boost",
                std::thread::current().name().unwrap_or("unnamed")
            );
        });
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
