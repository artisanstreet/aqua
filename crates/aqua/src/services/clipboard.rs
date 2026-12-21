use aqua_reactive::{ReadSignal, WriteSignal};
use aqua_shell::services::{ClipboardError, ClipboardImage};

use super::Settle;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipboardContents {
    pub text: Option<String>,
    pub html: Option<String>,
    pub image: Option<ClipboardImage>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardOperation {
    Read,
    Write,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("clipboard {operation:?} failed: {source}")]
pub struct ClipboardFailure {
    pub operation: ClipboardOperation,
    #[source]
    pub source: ClipboardError,
}

#[derive(Clone, Copy)]
pub struct ClipboardService {
    pub(super) settle: aqua_reactive::Stored<Settle>,
    pub(super) failure: ReadSignal<Option<ClipboardFailure>>,
}

impl ClipboardService {
    pub fn write_text(&self, text: impl Into<String>) -> Result<(), ClipboardError> {
        system::write_text(text.into())
    }

    pub fn read_text(&self) -> Result<Option<String>, ClipboardError> {
        system::read_text()
    }

    pub fn read(self, callback: impl FnOnce(Result<ClipboardContents, ClipboardError>) + 'static) {
        system::read(self.settle.get(), Box::new(callback));
    }

    pub fn write(
        self,
        contents: ClipboardContents,
        callback: impl FnOnce(Result<(), ClipboardError>) + 'static,
    ) {
        system::write(self.settle.get(), contents, Box::new(callback));
    }

    pub fn failure(self) -> ReadSignal<Option<ClipboardFailure>> {
        self.failure
    }
}

pub(super) fn report_failures(settle: Settle, failure: WriteSignal<Option<ClipboardFailure>>) {
    system::report_failures(std::rc::Rc::new(move |reported: ClipboardFailure| {
        settle.settle(move || failure.set(Some(reported)));
    }));
}

type Reading = Box<dyn FnOnce(Result<ClipboardContents, ClipboardError>)>;
type Writing = Box<dyn FnOnce(Result<(), ClipboardError>)>;

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
mod system {
    use std::rc::Rc;

    use aqua_shell::services::{Clipboard, ClipboardBackend, ClipboardError};

    use super::{ClipboardContents, ClipboardFailure, Reading, Settle, Writing};
    use crate::native::platform::shell;

    fn open() -> Result<Box<dyn Clipboard>, ClipboardError> {
        match shell::services::app_clipboard() {
            (clipboard, ClipboardBackend::System) => Ok(clipboard),
            (_, ClipboardBackend::MemoryFallback) => {
                Err(ClipboardError::Unavailable("system clipboard"))
            }
        }
    }

    pub(super) fn write_text(text: String) -> Result<(), ClipboardError> {
        open()?.set_text(text)
    }

    pub(super) fn read_text() -> Result<Option<String>, ClipboardError> {
        open()?.get_text()
    }

    pub(super) fn read(settle: Settle, callback: Reading) {
        let result = open().and_then(|mut clipboard| read_from(&mut *clipboard));
        settle.settle(move || callback(result));
    }

    pub(super) fn write(settle: Settle, contents: ClipboardContents, callback: Writing) {
        let result = open().and_then(|mut clipboard| write_to(&mut *clipboard, contents));
        settle.settle(move || callback(result));
    }

    pub(super) fn report_failures(_sink: Rc<dyn Fn(ClipboardFailure)>) {}

    fn read_from(clipboard: &mut dyn Clipboard) -> Result<ClipboardContents, ClipboardError> {
        let optional = |result: Result<Option<String>, ClipboardError>| match result {
            Err(ClipboardError::Unsupported(_)) => Ok(None),
            other => other,
        };
        let image = match clipboard.get_image() {
            Err(ClipboardError::Unsupported(_)) => None,
            other => other?,
        };
        Ok(ClipboardContents {
            text: clipboard.get_text()?,
            html: optional(clipboard.get_html())?,
            image,
        })
    }

    fn write_to(
        clipboard: &mut dyn Clipboard,
        contents: ClipboardContents,
    ) -> Result<(), ClipboardError> {
        match contents {
            ClipboardContents {
                text: None,
                html: None,
                image: None,
            } => clipboard.clear(),
            ClipboardContents {
                text: None,
                html: None,
                image: Some(image),
            } => clipboard.set_image(image),
            ClipboardContents {
                text,
                html: Some(html),
                image: None,
            } => clipboard.set_html(html, text.unwrap_or_default()),
            ClipboardContents {
                text: Some(text),
                html: None,
                image: None,
            } => clipboard.set_text(text),
            ClipboardContents { image: Some(_), .. } => {
                Err(ClipboardError::Unsupported("image together with text"))
            }
        }
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod system {
    use std::rc::Rc;

    use aqua_shell::services::{Clipboard, ClipboardError};

    use super::{ClipboardContents, ClipboardFailure, Reading, Settle, Writing};
    use crate::web::clipboard as page;

    pub(super) fn write_text(text: String) -> Result<(), ClipboardError> {
        page::BrowserClipboard.set_text(text)
    }

    pub(super) fn read_text() -> Result<Option<String>, ClipboardError> {
        Err(ClipboardError::Unavailable(
            "the browser hands out the clipboard asynchronously; use ClipboardService::read",
        ))
    }

    pub(super) fn read(settle: Settle, callback: Reading) {
        let reading = page::read();
        wasm_bindgen_futures::spawn_local(async move {
            let result = reading.await;
            settle.settle(move || callback(result));
        });
    }

    pub(super) fn write(settle: Settle, contents: ClipboardContents, callback: Writing) {
        let writing = page::write(contents);
        wasm_bindgen_futures::spawn_local(async move {
            let result = writing.await;
            settle.settle(move || callback(result));
        });
    }

    pub(super) fn report_failures(sink: Rc<dyn Fn(ClipboardFailure)>) {
        page::report_failures(sink);
    }
}
