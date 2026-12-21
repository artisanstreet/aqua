#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsupported {
    Position,
    Reposition,
    Unminimize,
    Minimize,
    ConstrainedSize,
    Topmost,
    Fullscreen,
    Maximize,
    CloseButton,
    Activation,
    Export,
    Lowering,
    RawMouse,
}

impl Unsupported {
    pub fn reason(self) -> &'static str {
        match self {
            Unsupported::Position => "global window position on Wayland",
            Unsupported::Reposition => "moving an open popup on this compositor",
            Unsupported::Unminimize => {
                "restoring a minimized window on a compositor without xdg-activation"
            }
            Unsupported::Minimize => "minimizing a window on this compositor",
            Unsupported::ConstrainedSize => "size of a maximized, tiled or fullscreen window",
            Unsupported::Topmost => "always-on-top windows",
            Unsupported::Fullscreen => "fullscreen windows on this compositor",
            Unsupported::Maximize => "maximizing a window on this compositor",
            Unsupported::CloseButton => {
                "disabling the close button of a title bar the compositor draws"
            }
            Unsupported::Activation => "activating a window on this compositor",
            Unsupported::Export => {
                "handing a window to other clients (xdg-foreign) on this compositor"
            }
            Unsupported::Lowering => "sending a window to the back",
            Unsupported::RawMouse => "raw mouse input",
        }
    }
}

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unsupported on Wayland: {}", self.reason())
    }
}

impl std::error::Error for Unsupported {}
