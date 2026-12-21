use std::os::unix::ffi::OsStrExt;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::Duration;

use aqua_shell::services::ClipboardError;
use wayland_client::Connection;

use crate::clipboard::{self, MAX_IMAGE_BYTES, MAX_TEXT_BYTES, MAX_URI_LIST_BYTES};
use crate::data_device::{read_slot, Offer};
use crate::formats::{self, Content};
use crate::Waker;

#[derive(Debug, thiserror::Error)]
pub(super) enum ReadError {
    #[error("too many transfers in progress")]
    Busy,
    #[error("cannot start a transfer")]
    Start(#[source] std::io::Error),
    #[error(transparent)]
    Receive(#[from] ClipboardError),
    #[error("the offer contained no local files")]
    NoFiles,
    #[error("the offer contained no text")]
    NoText,
}

#[derive(Debug, Clone)]
pub(super) enum Format {
    Files(String),
    Image,
    Text(String),
}

impl Format {
    pub(super) fn choose(offer: &Offer) -> Option<Self> {
        let mimes = offer.mimes();
        let find = |wanted: &str| {
            mimes
                .iter()
                .find(|mime| mime.eq_ignore_ascii_case(wanted))
                .cloned()
        };
        if let Some(mime) = formats::FILES.iter().find_map(|mime| find(mime)) {
            return Some(Self::Files(mime));
        }
        if mimes.iter().any(|mime| mime == formats::PNG) {
            return Some(Self::Image);
        }
        formats::TEXT
            .iter()
            .find_map(|mime| find(mime))
            .map(Self::Text)
    }

    pub(super) fn mime(&self) -> &str {
        match self {
            Self::Files(mime) | Self::Text(mime) => mime,
            Self::Image => formats::PNG,
        }
    }

    fn max_bytes(&self) -> usize {
        match self {
            Self::Files(_) => MAX_URI_LIST_BYTES,
            Self::Text(_) => MAX_TEXT_BYTES,
            Self::Image => MAX_IMAGE_BYTES,
        }
    }

    fn decode(&self, bytes: Vec<u8>) -> Result<Content, ReadError> {
        match self {
            Self::Files(_) => {
                let paths = formats::parse_files(&bytes);
                if paths.is_empty()
                    || paths
                        .iter()
                        .any(|path| path.as_os_str().as_bytes().contains(&0))
                {
                    return Err(ReadError::NoFiles);
                }
                Ok(Content::Files(paths))
            }
            Self::Text(_) if bytes.is_empty() => Err(ReadError::NoText),
            Self::Text(_) => Ok(Content::Text(formats::parse_text(bytes))),
            Self::Image => Ok(Content::Image(formats::decode_png(&bytes)?)),
        }
    }

    pub(super) fn read(
        &self,
        connection: &Connection,
        offer: &Offer,
        limit: Duration,
    ) -> Result<Reading, ReadError> {
        let slot = read_slot().ok_or(ReadError::Busy)?;
        let reader = clipboard::request(connection, offer, self.mime())?;
        let (send, receive) = channel();
        let waker = Waker::current();
        let format = self.clone();
        std::thread::Builder::new()
            .name("aqua-drop".into())
            .spawn(move || {
                let result = clipboard::read_pipe(reader, limit, format.max_bytes())
                    .map_err(ReadError::Receive)
                    .and_then(|bytes| format.decode(bytes));
                drop(slot);
                if send.send(result).is_ok() {
                    waker.wake();
                }
            })
            .map_err(ReadError::Start)?;
        Ok(Reading(receive))
    }
}

pub(super) struct Reading(Receiver<Result<Content, ReadError>>);

impl Reading {
    pub(super) fn ready(&self) -> Option<Result<Content, ReadError>> {
        match self.0.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                unreachable!("the drop worker always reports its result")
            }
        }
    }
}
