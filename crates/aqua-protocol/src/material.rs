use crate::prefs::{prefers_opaque_frame, SystemPrefs};
use crate::shell::WindowMaterial;

pub const DWM_BACKDROP_MIN_BUILD: u32 = 22621;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum DwmSystemBackdrop {
    Auto = 0,
    None = 1,
    MainWindow = 2,
    TransientWindow = 3,
    TabbedWindow = 4,
}

impl DwmSystemBackdrop {
    pub fn of(material: WindowMaterial) -> Self {
        match material {
            WindowMaterial::Solid | WindowMaterial::Vibrancy(_) => DwmSystemBackdrop::None,
            WindowMaterial::Mica => DwmSystemBackdrop::MainWindow,
            WindowMaterial::Tabbed => DwmSystemBackdrop::TabbedWindow,
            WindowMaterial::Acrylic => DwmSystemBackdrop::TransientWindow,
        }
    }
}

pub fn needs_alpha_surface(material: WindowMaterial) -> bool {
    material != WindowMaterial::Solid
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialDecision {
    Apply(WindowMaterial),
    Fallback(&'static str),
}

pub fn decide(
    requested: WindowMaterial,
    build: Option<u32>,
    prefs: &SystemPrefs,
) -> MaterialDecision {
    match (requested, build, prefers_opaque_frame(prefs)) {
        (WindowMaterial::Vibrancy(_), _, _) => {
            MaterialDecision::Fallback("vibrancy requires AppKit")
        }
        (WindowMaterial::Solid, _, _) => MaterialDecision::Apply(WindowMaterial::Solid),
        (_, _, true) => MaterialDecision::Fallback("high contrast or transparency effects off"),
        (_, Some(build), _) if build < DWM_BACKDROP_MIN_BUILD => {
            MaterialDecision::Fallback("system backdrop needs Windows 11 build 22621")
        }
        (material, _, _) => MaterialDecision::Apply(material),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialCapability {
    pub requested: WindowMaterial,
    pub supported: bool,
    pub active: WindowMaterial,
    pub reason: &'static str,
}

impl MaterialCapability {
    pub fn fallback(requested: WindowMaterial, reason: &'static str) -> Self {
        Self {
            requested,
            supported: false,
            active: WindowMaterial::Solid,
            reason,
        }
    }

    pub fn available(requested: WindowMaterial, reason: &'static str) -> Self {
        Self {
            requested,
            supported: true,
            active: requested,
            reason,
        }
    }
}

pub fn select_material(requested: WindowMaterial, prefs: &SystemPrefs) -> WindowMaterial {
    match decide(requested, None, prefs) {
        MaterialDecision::Apply(material) => material,
        MaterialDecision::Fallback(_) => WindowMaterial::Solid,
    }
}
