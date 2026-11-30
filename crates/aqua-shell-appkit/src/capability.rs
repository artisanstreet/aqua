use aqua_protocol::prefs::SystemPrefs;
use aqua_protocol::{MaterialCapability, WindowMaterial};

pub fn material_capability(requested: WindowMaterial) -> MaterialCapability {
    match requested {
        WindowMaterial::Solid => MaterialCapability::available(requested, "default opaque window"),
        WindowMaterial::Vibrancy(_) => {
            MaterialCapability::available(requested, "AppKit visual effect view")
        }
        _ => MaterialCapability::fallback(requested, "DWM materials require Windows"),
    }
}

pub fn query_preferences() -> SystemPrefs {
    crate::prefs::query()
}
