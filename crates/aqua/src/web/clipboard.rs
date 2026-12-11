use aqua_shell::services::{Clipboard, ClipboardError};
use wasm_bindgen_futures::JsFuture;

#[derive(Default)]
pub(super) struct BrowserClipboard {
    last_written: Option<String>,
}

impl Clipboard for BrowserClipboard {
    fn get_text(&mut self) -> Result<Option<String>, ClipboardError> {
        Ok(self.last_written.clone())
    }

    fn set_text(&mut self, text: String) -> Result<(), ClipboardError> {
        let browser = web_sys::window().ok_or(ClipboardError::Unavailable("no browser window"))?;
        let written = browser.navigator().clipboard().write_text(&text);
        self.last_written = Some(text);
        wasm_bindgen_futures::spawn_local(async move {
            if let Err(error) = JsFuture::from(written).await {
                web_sys::console::warn_1(&error);
            }
        });
        Ok(())
    }

    fn clear(&mut self) -> Result<(), ClipboardError> {
        self.set_text(String::new())
    }
}
