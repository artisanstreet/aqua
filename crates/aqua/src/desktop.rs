#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesktopRequest {
    Open { target: String },
    Badge,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{request:?} failed: {reason}")]
pub struct DesktopFailure {
    pub request: DesktopRequest,
    pub reason: String,
    pub occurrence: u64,
}

impl DesktopFailure {
    pub fn new(request: DesktopRequest, reason: impl Into<String>) -> DesktopFailure {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        DesktopFailure {
            request,
            reason: reason.into(),
            occurrence: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        }
    }
}
