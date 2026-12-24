#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsupported {
    Position,
    Activation,
    Size,
    Minimize,
    Maximize,
}

impl Unsupported {
    pub fn reason(self) -> &'static str {
        match self {
            Unsupported::Position => "placing a window: iOS positions every scene itself",
            Unsupported::Activation => {
                "activating a window: this device or app shows one scene, or the window has none yet"
            }
            Unsupported::Size => "sizing a window: iOS sizes every scene itself",
            Unsupported::Minimize => "minimizing a window: iOS has no minimized state",
            Unsupported::Maximize => "maximizing a window: iOS sizes every scene itself",
        }
    }
}

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unsupported on iOS: {}", self.reason())
    }
}

impl std::error::Error for Unsupported {}
