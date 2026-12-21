use aqua_core::Point;
use aqua_reactive::Stored;

use super::{PickedFile, Settle};

#[derive(Clone)]
pub struct Dropped {
    pub at: Option<Point>,
    pub files: Vec<PickedFile>,
    pub text: Option<String>,
    pub html: Option<String>,
    pub urls: Vec<String>,
}

pub(super) type Receiver = std::rc::Rc<dyn Fn(Dropped)>;

#[derive(Clone, Copy)]
pub struct DropService {
    pub(super) settle: Stored<Settle>,
    pub(super) receiver: Stored<Option<Receiver>>,
}

impl DropService {
    pub fn on_drop(self, receive: impl Fn(Dropped) + 'static) {
        let receive: Receiver = std::rc::Rc::new(receive);
        system::listen(self.settle.get(), std::rc::Rc::clone(&receive));
        self.receiver.update(|slot| *slot = Some(receive));
    }

    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    pub(super) fn deliver_paths(self, paths: &[std::path::PathBuf], at: Option<Point>) {
        if let Some(receive) = self.receiver.get() {
            receive(Dropped {
                at,
                files: paths
                    .iter()
                    .map(|path| PickedFile::at_path(path.clone(), self.settle.get()))
                    .collect(),
                text: None,
                html: None,
                urls: Vec::new(),
            });
        }
    }

    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    pub(super) fn deliver_paths(self, _paths: &[std::path::PathBuf], _at: Option<Point>) {}
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
mod system {
    use super::{Receiver, Settle};

    pub(super) fn listen(_settle: Settle, _receive: Receiver) {}
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod system {
    use std::rc::Rc;

    use super::{Dropped, PickedFile, Receiver, Settle};
    use crate::web::drops::{self, PageDrop};

    pub(super) fn listen(settle: Settle, receive: Receiver) {
        drops::listen(Rc::new(move |drop: PageDrop| {
            let dropped = Dropped {
                at: Some(drop.at),
                files: drop
                    .files
                    .into_iter()
                    .map(|file| PickedFile::in_browser(file, settle.clone()))
                    .collect(),
                text: drop.text,
                html: drop.html,
                urls: drop.urls,
            };
            let receive = Rc::clone(&receive);
            settle.settle(move || receive(dropped));
        }));
    }
}
