pub use crate::clipboard::SystemClipboard;
pub use aqua_shell::services::{
    Clipboard, ClipboardBackend, ClipboardError, ClipboardImage, MemoryClipboard,
};

pub fn app_clipboard() -> (Box<dyn Clipboard>, ClipboardBackend) {
    (Box::new(SystemClipboard), ClipboardBackend::System)
}
