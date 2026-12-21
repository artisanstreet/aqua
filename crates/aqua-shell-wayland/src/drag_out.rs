use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use aqua_protocol::WindowId;
use aqua_shell::services::ClipboardError;
pub use aqua_shell::services::ClipboardImage;
use wayland_client::protocol::wl_data_device_manager::DndAction;
use wayland_client::protocol::wl_data_source::{self, WlDataSource};
use wayland_client::{Connection, Dispatch, QueueHandle};

use crate::formats::{Content, Encoded};
use crate::looping::drag_ended;
use crate::state::{self, Shell};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DragContentError {
    #[error("a file drag needs at least one file")]
    NoFiles,
    #[error("{path} is not an absolute path", path = path.display())]
    RelativePath { path: PathBuf },
    #[error("file {index} has a null byte in its path")]
    InvalidPath { index: usize },
    #[error("a text drag needs some text")]
    NoText,
}

#[derive(Debug, Clone)]
pub struct DragContent(Content);

impl DragContent {
    pub fn files(paths: Vec<PathBuf>) -> Result<Self, DragContentError> {
        if paths.is_empty() {
            return Err(DragContentError::NoFiles);
        }
        for (index, path) in paths.iter().enumerate() {
            if !path.is_absolute() {
                return Err(DragContentError::RelativePath { path: path.clone() });
            }
            if path.as_os_str().as_bytes().contains(&0) {
                return Err(DragContentError::InvalidPath { index });
            }
        }
        Ok(Self(Content::Files(paths)))
    }

    pub fn text(text: impl Into<String>) -> Result<Self, DragContentError> {
        match text.into() {
            text if text.is_empty() => Err(DragContentError::NoText),
            text => Ok(Self(Content::Text(text))),
        }
    }

    pub fn image(pixels: ClipboardImage, _suggested_name: &str) -> Self {
        Self(Content::Image(pixels))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragOutcome {
    Copied,
    Cancelled,
}

#[derive(Debug, thiserror::Error)]
pub enum DragError {
    #[error("the drag origin {window:?} is closed")]
    Closed { window: WindowId },
    #[error("the compositor has no version 3 data device for {window:?}")]
    Unsupported { window: WindowId },
    #[error("there is no active pointer or touch press in {window:?}")]
    NoGrab { window: WindowId },
    #[error("cannot start a drag from {window:?} while dragging from {origin:?}")]
    AlreadyDragging { window: WindowId, origin: WindowId },
    #[error("cannot encode the drag from {window:?}")]
    Encode {
        window: WindowId,
        #[source]
        source: ClipboardError,
    },
}

pub type DragHandler = Box<dyn FnOnce(Result<DragOutcome, DragError>)>;

pub(crate) struct Outgoing {
    window: WindowId,
    source: WlDataSource,
    on_done: DragHandler,
}

impl Outgoing {
    fn finish(self, result: Result<DragOutcome, DragError>) {
        self.source.destroy();
        drag_ended(self.on_done, result);
    }
}

pub(crate) fn cancel(shell: &mut Shell) {
    if let Some(drag) = shell.outgoing.take() {
        drag.finish(Ok(DragOutcome::Cancelled));
    }
}

pub(crate) fn forget(shell: &mut Shell, window: WindowId) {
    if shell
        .outgoing
        .as_ref()
        .is_some_and(|drag| drag.window == window)
    {
        cancel(shell);
    }
}

fn begin(
    shell: &mut Shell,
    window: WindowId,
    content: DragContent,
) -> Result<WlDataSource, DragError> {
    let record = shell
        .windows
        .get(&window)
        .ok_or(DragError::Closed { window })?;
    if let Some(drag) = &shell.outgoing {
        return Err(DragError::AlreadyDragging {
            window,
            origin: drag.window,
        });
    }
    let manager = shell
        .globals
        .data_device
        .as_ref()
        .ok_or(DragError::Unsupported { window })?;
    let device = shell
        .transfer
        .drag_device()
        .ok_or(DragError::Unsupported { window })?;
    let serial = shell
        .seat
        .pointer
        .as_mut()
        .and_then(|pointer| pointer.take_grab(window))
        .or_else(|| {
            shell
                .seat
                .touch
                .as_mut()
                .and_then(|touch| touch.take_grab(window))
        })
        .ok_or(DragError::NoGrab { window })?;
    let payload = Encoded::new(content.0).map_err(|source| DragError::Encode { window, source })?;
    let mimes = payload
        .formats
        .iter()
        .map(|(mime, _)| *mime)
        .collect::<Vec<_>>();
    let source = manager.create_data_source(&shell.qh, payload);
    for mime in mimes {
        source.offer(mime.to_owned());
    }
    source.set_actions(DndAction::Copy);
    device.start_drag(Some(&source), &record.core.surface, None, serial);
    Ok(source)
}

pub fn start(window: WindowId, content: DragContent, on_done: DragHandler) {
    match state::try_with(|shell| begin(shell, window, content)) {
        None => on_done(Err(DragError::Closed { window })),
        Some(Err(error)) => drag_ended(on_done, Err(error)),
        Some(Ok(source)) => state::with(|shell| {
            shell.outgoing = Some(Outgoing {
                window,
                source,
                on_done,
            });
        }),
    }
}

impl Dispatch<WlDataSource, Encoded> for Shell {
    fn event(
        shell: &mut Self,
        source: &WlDataSource,
        event: wl_data_source::Event,
        payload: &Encoded,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let outcome = match event {
            wl_data_source::Event::Send { mime_type, fd } => {
                return crate::data_device::serve(payload, &mime_type, fd);
            }
            wl_data_source::Event::DndFinished => DragOutcome::Copied,
            wl_data_source::Event::Cancelled => DragOutcome::Cancelled,
            wl_data_source::Event::DndDropPerformed
            | wl_data_source::Event::Target { .. }
            | wl_data_source::Event::Action { .. } => return,
            _ => unreachable!("version 3 data sources have no further events"),
        };
        if shell
            .outgoing
            .as_ref()
            .is_some_and(|drag| drag.source == *source)
        {
            let drag = shell
                .outgoing
                .take()
                .expect("invariant: the active source has a drag callback");
            drag.finish(Ok(outcome));
        }
    }
}
