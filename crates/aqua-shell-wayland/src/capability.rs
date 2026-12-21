use aqua_protocol::prefs::SystemPrefs;
use aqua_protocol::{MaterialCapability, WindowMaterial};

pub fn material_capability(requested: WindowMaterial) -> MaterialCapability {
    crate::backdrop::query(requested)
}

pub fn query_preferences() -> SystemPrefs {
    aqua_shell::fallback::capability::query_preferences()
}
