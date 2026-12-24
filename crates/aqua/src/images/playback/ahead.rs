use super::{DecodedImage, Frame, ImageAssetError, MediaError, Taken};
use crate::mailbox::Wake;
use aqua_media::decode::{animation, browser};
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

pub(in crate::images) enum Stream {
    Rust(animation::stream::Stream),
    Browser(browser::Stream),
}

impl Stream {
    pub(in crate::images) fn bytes(&self) -> u64 {
        match self {
            Self::Rust(stream) => stream.bytes(),
            Self::Browser(stream) => stream.bytes(),
        }
    }

    pub(in crate::images) fn poster(&self) -> &Arc<DecodedImage> {
        match self {
            Self::Rust(stream) => stream.poster(),
            Self::Browser(stream) => stream.poster(),
        }
    }

    pub(super) fn delay(&self) -> Duration {
        match self {
            Self::Rust(stream) => stream.delay(),
            Self::Browser(stream) => stream.delay(),
        }
    }
}

enum Frames {
    Opening(Arc<Stream>),
    Rust(Box<dyn Iterator<Item = Frame>>),
    Browser(browser::Player),
}

impl Frames {
    async fn next(&mut self) -> Result<Option<animation::AnimationFrame>, MediaError> {
        if let Self::Opening(stream) = self {
            *self = match stream.as_ref() {
                Stream::Rust(stream) => Self::Rust(Box::new(stream.playback())),
                Stream::Browser(stream) => Self::Browser(stream.playback().await?),
            };
        }
        match self {
            Self::Rust(frames) => frames.next().transpose(),
            Self::Browser(player) => player.next_frame().await.transpose(),
            Self::Opening(_) => {
                unreachable!("invariant: playback was opened before requesting a frame")
            }
        }
    }
}

enum Next {
    Decoding,
    Ready(animation::AnimationFrame, Frames),
    Failed(MediaError),
    Finished,
}

#[derive(Default)]
pub(in crate::images) struct Pool;

pub(super) struct Source {
    next: Rc<RefCell<Next>>,
    wake: Wake,
}

impl Pool {
    pub(super) fn start(
        &mut self,
        _id: aqua_core::ImageId,
        stream: &Arc<Stream>,
        assets: &super::super::ImageAssets,
    ) -> Result<Source, ImageAssetError> {
        let wake = super::super::lock(&assets.state)
            .wake
            .clone()
            .expect("invariant: image assets have a wake callback");
        let source = Source {
            next: Rc::new(RefCell::new(Next::Decoding)),
            wake,
        };
        source.advance(Frames::Opening(Arc::clone(stream)));
        Ok(source)
    }
}

async fn decode_next(next: Weak<RefCell<Next>>, wake: Wake, mut frames: Frames) {
    let result = match browser::yield_now().await {
        Ok(()) if next.strong_count() == 0 => return,
        Ok(()) => frames.next().await,
        Err(error) => Err(error),
    };
    if let Some(next) = next.upgrade() {
        *next.borrow_mut() = match result {
            Ok(Some(frame)) => Next::Ready(frame, frames),
            Ok(None) => Next::Finished,
            Err(error) => Next::Failed(error),
        };
        wake();
    }
}

impl Source {
    fn advance(&self, frames: Frames) {
        wasm_bindgen_futures::spawn_local(decode_next(
            Rc::downgrade(&self.next),
            Arc::clone(&self.wake),
            frames,
        ));
    }

    pub(super) fn take(&self) -> Result<Taken, ImageAssetError> {
        let next = self.next.replace(Next::Decoding);
        Ok(match next {
            Next::Ready(frame, frames) => {
                self.advance(frames);
                Taken::Frame(Ok(frame))
            }
            Next::Failed(error) => {
                self.next.replace(Next::Finished);
                Taken::Frame(Err(error))
            }
            Next::Finished => {
                self.next.replace(Next::Finished);
                Taken::Finished
            }
            Next::Decoding => Taken::Pending,
        })
    }
}
