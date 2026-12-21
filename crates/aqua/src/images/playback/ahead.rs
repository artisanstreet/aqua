use super::{Frame, ImageAssetError, Stream, Taken};
use crate::mailbox::Wake;
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;

enum Next {
    Decoding,
    Ready(Frame),
    Finished,
}

struct Ahead {
    frames: Box<dyn Iterator<Item = Frame>>,
    next: Next,
}

#[derive(Default)]
pub(in crate::images) struct Pool;

pub(super) struct Source {
    ahead: Rc<RefCell<Ahead>>,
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
            ahead: Rc::new(RefCell::new(Ahead {
                frames: Box::new(stream.playback()),
                next: Next::Decoding,
            })),
            wake,
        };
        source.advance();
        Ok(source)
    }
}

async fn decode_next(ahead: Weak<RefCell<Ahead>>, wake: Wake) {
    let yielded = aqua_media::decode::browser::yield_now().await;
    let Some(ahead) = ahead.upgrade() else {
        return;
    };
    {
        let mut ahead = ahead.borrow_mut();
        ahead.next = match yielded {
            Ok(()) => ahead.frames.next().map_or(Next::Finished, Next::Ready),
            Err(error) => Next::Ready(Err(error)),
        };
    }
    wake();
}

impl Source {
    fn advance(&self) {
        wasm_bindgen_futures::spawn_local(decode_next(
            Rc::downgrade(&self.ahead),
            Arc::clone(&self.wake),
        ));
    }

    pub(super) fn take(&self) -> Result<Taken, ImageAssetError> {
        let taken = {
            let mut ahead = self.ahead.borrow_mut();
            match std::mem::replace(&mut ahead.next, Next::Decoding) {
                Next::Ready(frame) => Taken::Frame(frame),
                Next::Finished => {
                    ahead.next = Next::Finished;
                    Taken::Finished
                }
                Next::Decoding => Taken::Pending,
            }
        };
        if let Taken::Frame(Ok(_)) = taken {
            self.advance();
        }
        Ok(taken)
    }
}
