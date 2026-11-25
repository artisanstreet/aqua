use aqua_core::Oklch;
use aqua_protocol::WindowMaterial;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WindowsBackdrop {
    Solid(Oklch),
    Mica,
    MicaAlt,
    Acrylic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vibrancy {
    UnderWindow,
    Sidebar,
    Popover,
    Menu,
    Hud,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MacosBackdrop {
    Solid(Oklch),
    Vibrancy(Vibrancy),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LinuxBackdrop {
    Solid(Oklch),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Backdrop {
    pub windows: WindowsBackdrop,
    pub macos: MacosBackdrop,
    pub linux: LinuxBackdrop,
    pub fallback: Oklch,
}

impl Backdrop {
    #[must_use]
    pub const fn solid(color: Oklch) -> Self {
        Self {
            windows: WindowsBackdrop::Solid(color),
            macos: MacosBackdrop::Solid(color),
            linux: LinuxBackdrop::Solid(color),
            fallback: color,
        }
    }

    #[must_use]
    pub const fn windows(mut self, backdrop: WindowsBackdrop) -> Self {
        self.windows = backdrop;
        self
    }

    #[must_use]
    pub const fn macos(mut self, backdrop: MacosBackdrop) -> Self {
        self.macos = backdrop;
        self
    }

    #[must_use]
    pub const fn linux(mut self, backdrop: LinuxBackdrop) -> Self {
        self.linux = backdrop;
        self
    }

    #[must_use]
    pub const fn fallback(mut self, color: Oklch) -> Self {
        self.fallback = color;
        self
    }

    #[must_use]
    pub const fn resolve_window_material(self) -> WindowMaterial {
        #[cfg(windows)]
        {
            match self.windows {
                WindowsBackdrop::Solid(_) => WindowMaterial::Solid,
                WindowsBackdrop::Mica => WindowMaterial::Mica,
                WindowsBackdrop::MicaAlt => WindowMaterial::MicaAlt,
                WindowsBackdrop::Acrylic => WindowMaterial::Acrylic,
            }
        }
        #[cfg(not(windows))]
        {
            WindowMaterial::Solid
        }
    }
}

impl Default for Backdrop {
    fn default() -> Self {
        Self::solid(Oklch::new(0.18, 0.008, 260.0))
    }
}
