use crate::data_device::{Board, Offer, Snapshot};
use crate::formats::{self, Content, Encoded};
use crate::state;
use aqua_shell::services::{Clipboard, ClipboardError, ClipboardImage};
use rustix::event::{poll, PollFd, PollFlags};
use std::marker::PhantomData;
use std::os::fd::{AsFd, OwnedFd};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use wayland_client::backend::WaylandError;
use wayland_client::Connection;

const READ_LIMIT: Duration = Duration::from_millis(500);
const SETTLE_LIMIT: Duration = Duration::from_millis(500);
pub(crate) const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const MAX_URI_LIST_BYTES: usize = 1024 * 1024;
const DISCONNECTED: ClipboardError =
    ClipboardError::Unavailable("the Wayland shell is not connected on this thread");

fn os(what: &str, error: impl std::fmt::Display) -> ClipboardError {
    ClipboardError::Os(format!("{what}: {error}"))
}

pub(crate) fn read_pipe(
    reader: OwnedFd,
    limit: Duration,
    max_bytes: usize,
) -> Result<Vec<u8>, ClipboardError> {
    let deadline = Instant::now() + limit;
    let mut bytes = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            drop(reader);
            return Err(ClipboardError::Unavailable(
                "the selection owner did not answer in time",
            ));
        }
        let timeout = crate::clock::timespec(remaining);
        let mut fds = [PollFd::new(&reader, PollFlags::IN)];
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) => {
                drop(reader);
                return Err(ClipboardError::Unavailable(
                    "the selection owner did not answer in time",
                ));
            }
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(error) => return Err(os("poll", error)),
        }
        match rustix::io::read(&reader, &mut chunk) {
            Ok(0) => return Ok(bytes),
            Ok(read) => {
                if bytes.len().saturating_add(read) > max_bytes {
                    drop(reader);
                    return Err(ClipboardError::Unavailable(
                        "the selection exceeded the size limit",
                    ));
                }
                bytes.extend_from_slice(&chunk[..read]);
            }
            Err(rustix::io::Errno::INTR | rustix::io::Errno::AGAIN) => {}
            Err(error) => return Err(os("reading the selection", error)),
        }
    }
}

pub(crate) fn receive(
    conn: &Connection,
    offer: &Offer,
    mime: &str,
    limit: Duration,
    max_bytes: usize,
) -> Result<Vec<u8>, ClipboardError> {
    read_pipe(request(conn, offer, mime)?, limit, max_bytes)
}

pub(crate) fn request(
    conn: &Connection,
    offer: &Offer,
    mime: &str,
) -> Result<OwnedFd, ClipboardError> {
    let (reader, writer) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)
        .map_err(|error| os("pipe", error))?;
    offer.receive(mime, writer.as_fd());
    drop(writer);
    match conn.flush() {
        Ok(()) => {}
        Err(WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {}
        Err(error) => return Err(os("wl_display_flush", error)),
    }
    Ok(reader)
}

fn connection() -> Result<Connection, ClipboardError> {
    state::try_with(|shell| shell.conn.clone()).ok_or(DISCONNECTED)
}

fn snapshot(board: Board) -> Result<Snapshot, ClipboardError> {
    state::try_with(|shell| shell.transfer.snapshot(board)).ok_or(DISCONNECTED)
}

fn first_offered(offer: &Offer, wanted: &[&str]) -> Option<String> {
    let offered = offer.mimes();
    wanted
        .iter()
        .find(|mime| offered.iter().any(|candidate| candidate == *mime))
        .map(|mime| (*mime).to_owned())
}

fn read<T>(
    board: Board,
    wanted: &[&str],
    max_bytes: usize,
    ours: impl FnOnce(&Content) -> Option<T>,
    theirs: impl FnOnce(Vec<u8>) -> Result<Option<T>, ClipboardError>,
) -> Result<Option<T>, ClipboardError> {
    crate::looping::refresh().map_err(|error| os("reading compositor events", error))?;
    match snapshot(board)? {
        Snapshot::Empty => Ok(None),
        Snapshot::Ours(payload) => Ok(ours(&payload.content)),
        Snapshot::Foreign(offer) => match first_offered(&offer, wanted) {
            None => Ok(None),
            Some(mime) => theirs(receive(
                &connection()?,
                &offer,
                &mime,
                READ_LIMIT,
                max_bytes,
            )?),
        },
    }
}

fn write(board: Board, content: Option<Content>) -> Result<(), ClipboardError> {
    let payload = content.map(Encoded::new).transpose()?;
    state::try_with(|shell| shell.set_selection(board, payload)).ok_or(DISCONNECTED)??;
    let settled = crate::looping::wait_until(SETTLE_LIMIT, "wl_display.sync", || {
        state::try_with(|shell| shell.transfer.is_settled(board))
    });
    if let Err(error) = settled {
        eprintln!("aqua: clipboard: {error}; keeping the copy as ours");
    }
    Ok(())
}

fn connect() -> Result<(), ClipboardError> {
    state::ensure().map_err(|error| os("connecting to the compositor", error))
}

pub struct SystemClipboard {
    _thread_bound: PhantomData<Rc<()>>,
}

impl SystemClipboard {
    pub fn new() -> Result<Self, ClipboardError> {
        connect()?;
        match state::with(|shell| shell.globals.data_device.is_some()) {
            true => Ok(Self {
                _thread_bound: PhantomData,
            }),
            false => Err(ClipboardError::Unavailable(
                "the compositor has no wl_data_device_manager",
            )),
        }
    }
}

impl Clipboard for SystemClipboard {
    fn get_text(&mut self) -> Result<Option<String>, ClipboardError> {
        read(
            Board::Clipboard,
            formats::TEXT,
            MAX_TEXT_BYTES,
            |content| match content {
                Content::Text(text) => Some(text.clone()),
                _ => None,
            },
            |bytes| Ok(Some(formats::parse_text(bytes))),
        )
    }

    fn set_text(&mut self, text: String) -> Result<(), ClipboardError> {
        write(Board::Clipboard, Some(Content::Text(text)))
    }

    fn clear(&mut self) -> Result<(), ClipboardError> {
        write(Board::Clipboard, None)
    }

    fn get_image(&mut self) -> Result<Option<ClipboardImage>, ClipboardError> {
        read(
            Board::Clipboard,
            formats::IMAGES,
            MAX_IMAGE_BYTES,
            |content| match content {
                Content::Image(image) => Some(image.clone()),
                _ => None,
            },
            |bytes| formats::decode_png(&bytes).map(Some),
        )
    }

    fn set_image(&mut self, image: ClipboardImage) -> Result<(), ClipboardError> {
        write(Board::Clipboard, Some(Content::Image(image)))
    }

    fn get_files(&mut self) -> Result<Option<Vec<PathBuf>>, ClipboardError> {
        read(
            Board::Clipboard,
            formats::FILES,
            MAX_URI_LIST_BYTES,
            |content| match content {
                Content::Files(files) => Some(files.clone()),
                _ => None,
            },
            |bytes| {
                let files = formats::parse_files(&bytes);
                Ok((!files.is_empty()).then_some(files))
            },
        )
    }

    fn set_files(&mut self, files: Vec<PathBuf>) -> Result<(), ClipboardError> {
        match files.is_empty() {
            true => self.clear(),
            false => write(Board::Clipboard, Some(Content::Files(files))),
        }
    }
}

pub struct PrimarySelection {
    _thread_bound: PhantomData<Rc<()>>,
}

impl PrimarySelection {
    pub fn new() -> Result<Self, ClipboardError> {
        connect()?;
        match state::with(|shell| shell.globals.primary_selection.is_some()) {
            true => Ok(Self {
                _thread_bound: PhantomData,
            }),
            false => Err(ClipboardError::Unsupported(
                "primary selection (the compositor has no zwp_primary_selection_device_manager_v1)",
            )),
        }
    }
}

impl Clipboard for PrimarySelection {
    fn get_text(&mut self) -> Result<Option<String>, ClipboardError> {
        read(
            Board::Primary,
            formats::TEXT,
            MAX_TEXT_BYTES,
            |content| match content {
                Content::Text(text) => Some(text.clone()),
                _ => None,
            },
            |bytes| Ok(Some(formats::parse_text(bytes))),
        )
    }

    fn set_text(&mut self, text: String) -> Result<(), ClipboardError> {
        write(Board::Primary, Some(Content::Text(text)))
    }

    fn clear(&mut self) -> Result<(), ClipboardError> {
        write(Board::Primary, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn read_pipe_reads_normal_and_exact_cap_payloads() {
        let (reader, writer) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).unwrap();
        let payload = vec![b'x'; 1024];
        let expected = payload.clone();
        let handle = std::thread::spawn(move || {
            let mut file = std::fs::File::from(writer);
            file.write_all(&payload).unwrap();
        });
        let received = read_pipe(reader, READ_LIMIT, 1024).unwrap();
        handle.join().unwrap();
        assert_eq!(received, expected);
    }

    #[test]
    fn read_pipe_rejects_oversized_stream_and_closes_reader() {
        let (reader, writer) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).unwrap();
        let handle = std::thread::spawn(move || {
            let mut file = std::fs::File::from(writer);
            let block = vec![b'A'; 64 * 1024];
            let mut broken_pipe = false;
            for _ in 0..1024 {
                match file.write_all(&block) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => {
                        broken_pipe = true;
                        break;
                    }
                    Err(error) => panic!("unexpected write error: {error}"),
                }
            }
            broken_pipe
        });
        let result = read_pipe(reader, READ_LIMIT, MAX_TEXT_BYTES);
        assert!(result.is_err(), "expected oversized stream to be rejected");
        let broken_pipe = handle.join().unwrap();
        assert!(broken_pipe, "expected peer writer to observe BrokenPipe");
    }

    #[test]
    fn read_pipe_enforces_total_deadline_on_trickle_stream() {
        let (reader, writer) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).unwrap();
        let handle = std::thread::spawn(move || {
            let mut file = std::fs::File::from(writer);
            for _ in 0..8 {
                std::thread::sleep(Duration::from_millis(200));
                if file.write_all(b"a").is_err() {
                    break;
                }
            }
        });
        let started = Instant::now();
        let result = read_pipe(reader, READ_LIMIT, MAX_TEXT_BYTES);
        let elapsed = started.elapsed();
        assert!(
            matches!(result, Err(ClipboardError::Unavailable(_))),
            "expected Unavailable timeout error, got {result:?}"
        );
        assert!(
            elapsed < Duration::from_millis(1000),
            "trickle read exceeded total deadline: {elapsed:?}"
        );
        handle.join().unwrap();
    }
}
