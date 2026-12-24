use super::{Frame, ImageAssetError, Stream, Taken};
use crate::mailbox::Wake;
use aqua_core::ImageId;
use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex, Weak};

enum Next {
    Requested,
    Waiting,
    Ready(Frame),
    Finished,
}

struct Request {
    stream: Arc<Stream>,
    next: Mutex<Next>,
    wake: Wake,
}

enum Command {
    Advance(ImageId, Weak<Request>),
    Stop(ImageId),
}

fn run(commands: mpsc::Receiver<Command>) {
    let mut streams = HashMap::new();
    for command in commands {
        match command {
            Command::Stop(id) => {
                streams.remove(&id);
            }
            Command::Advance(id, request) => {
                if let Some(request) = request.upgrade() {
                    let frames = streams
                        .entry(id)
                        .or_insert_with(|| request.stream.playback());
                    let next = frames.next().map_or(Next::Finished, Next::Ready);
                    let previous = std::mem::replace(&mut *super::super::lock(&request.next), next);
                    if matches!(previous, Next::Waiting) {
                        (request.wake)();
                    }
                }
            }
        }
    }
}

#[derive(Default)]
pub(in crate::images) struct Pool {
    workers: Vec<mpsc::Sender<Command>>,
    next: usize,
}

impl Pool {
    pub(super) fn start(
        &mut self,
        id: ImageId,
        stream: &Arc<Stream>,
        assets: &super::super::ImageAssets,
    ) -> Result<Source, ImageAssetError> {
        let (limit, wake) = {
            let state = super::super::lock(&assets.state);
            (
                state.budget.workers,
                state
                    .wake
                    .clone()
                    .expect("invariant: image assets have a wake callback"),
            )
        };
        let index = self.next;
        if index == self.workers.len() {
            let (send, receive) = mpsc::channel();
            std::thread::Builder::new()
                .name(format!("aqua-animation-{index}"))
                .spawn(move || run(receive))
                .map_err(|error| ImageAssetError::Worker(error.to_string()))?;
            self.workers.push(send);
        }
        self.next = (index + 1) % limit.max(1);
        let source = Source {
            worker: self.workers[index].clone(),
            id,
            request: Arc::new(Request {
                stream: Arc::clone(stream),
                next: Mutex::new(Next::Requested),
                wake,
            }),
        };
        source.advance()?;
        Ok(source)
    }
}

pub(super) struct Source {
    worker: mpsc::Sender<Command>,
    id: ImageId,
    request: Arc<Request>,
}

impl Source {
    fn advance(&self) -> Result<(), ImageAssetError> {
        self.worker
            .send(Command::Advance(self.id, Arc::downgrade(&self.request)))
            .map_err(|error| ImageAssetError::Worker(error.to_string()))
    }

    pub(super) fn take(&self) -> Result<Taken, ImageAssetError> {
        let mut next = super::super::lock(&self.request.next);
        match std::mem::replace(&mut *next, Next::Waiting) {
            Next::Ready(frame) => {
                if frame.is_ok() {
                    *next = Next::Requested;
                    self.advance()?;
                }
                Ok(Taken::Frame(frame))
            }
            Next::Finished => {
                *next = Next::Finished;
                Ok(Taken::Finished)
            }
            Next::Requested | Next::Waiting => Ok(Taken::Pending),
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        if let Err(error) = self.worker.send(Command::Stop(self.id)) {
            eprintln!("aqua: close animation {:?}: {error}", self.id);
        }
    }
}
