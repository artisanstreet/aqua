mod reader;

use crate::data_device::Offer;
use crate::formats::Content;
use crate::looping::emit;
use crate::state::Shell;
use aqua_core::Point;
use aqua_protocol::WindowId;
use aqua_shell::services::DroppedContent;
use aqua_shell::{FileDrag, ShellEvent};
use reader::{Format, ReadError, Reading};
use std::path::PathBuf;
use std::time::Duration;
use wayland_client::protocol::wl_data_device_manager::DndAction;
use wayland_client::protocol::wl_data_offer::WlDataOffer;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Proxy};

const PREVIEW_LIMIT: Duration = Duration::from_millis(200);
const READ_LIMIT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(crate) struct Drag {
    hover: Hover,
    pending: Vec<Pending>,
}

#[derive(Default)]
enum Hover {
    #[default]
    Idle,
    Refused(WlDataOffer),
    Accepted(Target, Preview),
}

enum Preview {
    Reading { start: Point, paths: Reading },
    Shown(Vec<PathBuf>),
    OnDrop,
}

struct Target {
    window: WindowId,
    position: Point,
    offer: WlDataOffer,
    format: Format,
}

struct Pending {
    target: Target,
    reading: Reading,
    preview: Preview,
}

impl Drop for Target {
    fn drop(&mut self) {
        self.offer.destroy();
    }
}

impl Target {
    fn read(&self, connection: &Connection, limit: Duration) -> Result<Reading, ReadError> {
        self.format
            .read(connection, &Offer::Data(self.offer.clone()), limit)
    }

    fn over(&self) {
        emit(
            self.window,
            ShellEvent::FileDrag(FileDrag::Over {
                position: self.position,
            }),
        );
    }

    fn enter(&self, start: Point, paths: &[PathBuf]) {
        emit(
            self.window,
            ShellEvent::FileDrag(FileDrag::Enter {
                paths: paths.to_vec(),
                position: start,
            }),
        );
        if start != self.position {
            self.over();
        }
    }

    fn complete(&self, result: Result<Content, ReadError>, preview: &Preview) {
        let position = self.position;
        let result = match (result, preview) {
            (Err(error), Preview::Shown(paths)) if !paths.is_empty() => {
                eprintln!(
                    "aqua: using file preview on {:?} after re-read failed: {error}",
                    self.window
                );
                Ok(Content::Files(paths.clone()))
            }
            (result, _) => result,
        };
        let event = match result {
            Ok(Content::Files(paths)) => {
                if let Preview::Reading { start, .. } = preview {
                    self.enter(*start, &paths);
                }
                ShellEvent::FileDrag(FileDrag::Drop { paths, position })
            }
            Ok(Content::Text(text)) => ShellEvent::ContentDropped {
                content: DroppedContent::Text(text),
                position,
            },
            Ok(Content::Image(image)) => ShellEvent::ContentDropped {
                content: DroppedContent::Image(image),
                position,
            },
            Err(error) => {
                eprintln!("aqua: drop on {:?} failed: {error}", self.window);
                if matches!(preview, Preview::Shown(_)) {
                    emit(self.window, ShellEvent::FileDrag(FileDrag::Leave));
                }
                return;
            }
        };
        emit(self.window, event);
        if self.offer.version() >= 3 {
            self.offer.finish();
        }
    }
}

impl Drag {
    pub(crate) fn deliver(&mut self) {
        if let Hover::Accepted(target, preview) = &mut self.hover
            && let Preview::Reading { start, paths } = preview
            && let Some(result) = paths.ready()
        {
            let paths = match result {
                Ok(Content::Files(paths)) => paths,
                Ok(Content::Text(_) | Content::Image(_)) => {
                    unreachable!("only file offers have previews")
                }
                Err(error) => {
                    eprintln!(
                        "aqua: file preview on {:?} failed, retrying at drop: {error}",
                        target.window
                    );
                    Vec::new()
                }
            };
            target.enter(*start, &paths);
            *preview = Preview::Shown(paths);
        }
        self.pending
            .retain(|pending| match pending.reading.ready() {
                None => true,
                Some(result) => {
                    pending.target.complete(result, &pending.preview);
                    false
                }
            });
    }

    pub(crate) fn forget(&mut self, window: WindowId) {
        if matches!(&self.hover, Hover::Accepted(target, _) if target.window == window) {
            self.hover = Hover::Idle;
        }
        self.pending
            .retain(|pending| pending.target.window != window);
    }
}

fn point((x, y): (f64, f64)) -> Point {
    Point::new(x as f32, y as f32)
}

fn refuse(offer: WlDataOffer, serial: u32) -> Hover {
    offer.accept(serial, None);
    if offer.version() >= 3 {
        offer.set_actions(DndAction::empty(), DndAction::empty());
    }
    Hover::Refused(offer)
}

pub(crate) fn entered(
    shell: &mut Shell,
    serial: u32,
    surface: &WlSurface,
    at: (f64, f64),
    offer: Option<WlDataOffer>,
) {
    left(shell);
    let Some(offer) = offer else {
        return;
    };
    let window = surface
        .data::<WindowId>()
        .copied()
        .filter(|id| shell.windows.get(id).is_some_and(|window| window.file_drop));
    let format = Format::choose(&Offer::Data(offer.clone()));
    let (Some(window), Some(format)) = (window, format) else {
        shell.drag.hover = refuse(offer, serial);
        return;
    };
    offer.accept(serial, Some(format.mime().to_owned()));
    if offer.version() >= 3 {
        offer.set_actions(DndAction::Copy, DndAction::Copy);
    }
    let position = point(at);
    let target = Target {
        window,
        position,
        offer,
        format,
    };
    let preview = match target.format {
        Format::Files(_) => match target.read(&shell.conn, PREVIEW_LIMIT) {
            Ok(paths) => Preview::Reading {
                start: position,
                paths,
            },
            Err(error) => {
                eprintln!("aqua: file preview on {window:?} failed, retrying at drop: {error}");
                target.enter(position, &[]);
                Preview::Shown(Vec::new())
            }
        },
        Format::Text(_) | Format::Image => Preview::OnDrop,
    };
    shell.drag.hover = Hover::Accepted(target, preview);
}

pub(crate) fn moved(shell: &mut Shell, at: (f64, f64)) {
    if let Hover::Accepted(target, preview) = &mut shell.drag.hover {
        target.position = point(at);
        if matches!(preview, Preview::Shown(_)) {
            target.over();
        }
    }
}

pub(crate) fn left(shell: &mut Shell) {
    match std::mem::take(&mut shell.drag.hover) {
        Hover::Accepted(target, Preview::Shown(_)) => {
            emit(target.window, ShellEvent::FileDrag(FileDrag::Leave))
        }
        Hover::Refused(offer) => offer.destroy(),
        Hover::Accepted(_, Preview::Reading { .. } | Preview::OnDrop) | Hover::Idle => {}
    }
}

pub(crate) fn dropped(shell: &mut Shell) {
    let (target, preview) = match std::mem::take(&mut shell.drag.hover) {
        Hover::Accepted(target, preview) => (target, preview),
        Hover::Idle => return,
        Hover::Refused(offer) => return offer.destroy(),
    };
    match target.read(&shell.conn, READ_LIMIT) {
        Ok(reading) => shell.drag.pending.push(Pending {
            target,
            reading,
            preview,
        }),
        Err(error) => target.complete(Err(error), &preview),
    }
}
