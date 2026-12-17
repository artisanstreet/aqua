use aqua_protocol::prefs::SystemPrefs;
use aqua_protocol::{MaterialCapability, WindowMaterial};

pub fn material_capability(requested: WindowMaterial) -> MaterialCapability {
    match requested {
        WindowMaterial::Solid => MaterialCapability::available(requested, "default opaque view"),
        _ => MaterialCapability::fallback(requested, "iOS apps fill the screen"),
    }
}

pub fn query_preferences() -> SystemPrefs {
    crate::prefs::query()
}
