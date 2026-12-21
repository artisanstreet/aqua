use aqua_protocol::prefs::SystemPrefs;
use aqua_protocol::{MaterialCapability, WindowMaterial};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextInputCapability {
    Unavailable,
    V1,
    V3,
}

pub fn text_input_capability() -> TextInputCapability {
    crate::state::try_with(|shell| shell.text_input.capability())
        .unwrap_or(TextInputCapability::Unavailable)
}

pub fn material_capability(requested: WindowMaterial) -> MaterialCapability {
    match requested {
        WindowMaterial::Solid => MaterialCapability::available(requested, "default opaque frame"),
        _ => MaterialCapability::fallback(
            requested,
            "no system backdrop protocol on this compositor",
        ),
    }
}

pub fn query_preferences() -> SystemPrefs {
    aqua_shell::fallback::capability::query_preferences()
}
