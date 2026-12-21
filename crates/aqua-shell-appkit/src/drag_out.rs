use crate::looping::{callback_done, emit};
use crate::view::AquaView;
use aqua_core::InputEvent;
use aqua_shell::ShellEvent;
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession, NSDraggingSource,
    NSEvent, NSImage, NSPasteboardItem, NSPasteboardTypePNG, NSPasteboardWriting, NSWorkspace,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSData, NSObject, NSPoint, NSRect, NSSize, NSString, NSURL,
};
use std::cell::RefCell;
use std::path::PathBuf;

const ICON_EDGE: f64 = 32.0;
const IMAGE_EDGE: f64 = 160.0;
const STACK_STEP: f64 = 6.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Files(Vec<PathBuf>),
    Text(String),
    PngImage(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Copied,
    Cancelled,
}

#[derive(Debug, thiserror::Error)]
pub enum DragError {
    #[error("a drag starts while the primary button is held in an Aqua window")]
    NoPress,
    #[error("another drag is still running")]
    AlreadyDragging,
    #[error("there is nothing to drag")]
    Empty,
    #[error("the dragged file {path:?} could not be inspected")]
    File {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{0:?} is not a usable absolute file path")]
    InvalidPath(PathBuf),
    #[error("the image is not a readable PNG")]
    UnreadableImage,
}

type Writer = Retained<ProtocolObject<dyn NSPasteboardWriting>>;

struct Piece {
    writer: Writer,
    image: Retained<NSImage>,
    size: NSSize,
}

type Done = Box<dyn FnOnce(Outcome)>;

struct SourceIvars {
    done: RefCell<Option<Done>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaDragSource"]
    #[ivars = SourceIvars]
    struct Source;

    unsafe impl NSObjectProtocol for Source {}

    unsafe impl NSDraggingSource for Source {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operations(
            &self,
            _session: &NSDraggingSession,
            _context: NSDraggingContext,
        ) -> NSDragOperation {
            NSDragOperation::Copy
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn ended(&self, _session: &NSDraggingSession, _at: NSPoint, operation: NSDragOperation) {
            let outcome = match operation.contains(NSDragOperation::Copy) {
                true => Outcome::Copied,
                false => Outcome::Cancelled,
            };
            let done = self
                .ivars()
                .done
                .take()
                .expect("invariant: each drag ends once");
            let source = RUNNING
                .take()
                .expect("invariant: a running drag owns its source");
            done(outcome);
            drop(source);
            callback_done();
        }
    }
);

thread_local! {
    static RUNNING: RefCell<Option<Retained<Source>>> = const { RefCell::new(None) };
}

fn fitted(size: NSSize, edge: f64) -> NSSize {
    let scale = (edge / size.width.max(size.height).max(1.0)).min(1.0);
    NSSize::new(size.width * scale, size.height * scale)
}

fn file(path: PathBuf) -> Result<Piece, DragError> {
    let url = match path.is_absolute() {
        true => NSURL::from_file_path(&path),
        false => None,
    };
    let (Some(url), Some(text)) = (url, path.to_str()) else {
        return Err(DragError::InvalidPath(path));
    };
    std::fs::metadata(&path).map_err(|source| DragError::File {
        path: path.clone(),
        source,
    })?;
    Ok(Piece {
        writer: ProtocolObject::from_retained(url),
        image: NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(text)),
        size: NSSize::new(ICON_EDGE, ICON_EDGE),
    })
}

#[allow(deprecated)]
fn text(text: &str) -> Piece {
    let kind = NSString::from_str("txt");
    Piece {
        writer: ProtocolObject::from_retained(NSString::from_str(text)),
        image: NSWorkspace::sharedWorkspace().iconForFileType(&kind),
        size: NSSize::new(ICON_EDGE, ICON_EDGE),
    }
}

fn png(bytes: &[u8]) -> Result<Piece, DragError> {
    let data = NSData::with_bytes(bytes);
    let image = NSImage::initWithData(NSImage::alloc(), &data).ok_or(DragError::UnreadableImage)?;
    let item = NSPasteboardItem::new();
    match bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        && item.setData_forType(&data, unsafe { NSPasteboardTypePNG })
    {
        true => Ok(Piece {
            writer: ProtocolObject::from_retained(item),
            size: fitted(image.size(), IMAGE_EDGE),
            image,
        }),
        false => Err(DragError::UnreadableImage),
    }
}

fn pieces(content: Content) -> Result<Vec<Piece>, DragError> {
    match content {
        Content::Files(paths) if paths.is_empty() => Err(DragError::Empty),
        Content::Files(paths) => paths.into_iter().map(file).collect(),
        Content::Text(content) if content.is_empty() => Err(DragError::Empty),
        Content::Text(content) => Ok(vec![text(&content)]),
        Content::PngImage(bytes) => png(&bytes).map(|piece| vec![piece]),
    }
}

fn pressed() -> Option<(Retained<AquaView>, Retained<NSEvent>)> {
    if NSEvent::pressedMouseButtons() & 1 == 0 {
        return None;
    }
    let id = crate::Window::engaged()?.id();
    crate::state::window(id, |window| {
        window
            .pointer
            .press
            .clone()
            .map(|press| (window.view.clone(), press))
    })
    .flatten()
}

pub fn begin(content: Content, done: impl FnOnce(Outcome) + 'static) -> Result<(), DragError> {
    let mtm = MainThreadMarker::new().expect("invariant: drags start on the main thread");
    if RUNNING.with_borrow(Option::is_some) {
        return Err(DragError::AlreadyDragging);
    }
    let (view, press) = pressed().ok_or(DragError::NoPress)?;
    let origin = view.convertPoint_fromView(press.locationInWindow(), None);
    let items: Vec<Retained<NSDraggingItem>> = pieces(content)?
        .into_iter()
        .enumerate()
        .map(|(index, piece)| {
            let item =
                NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), &piece.writer);
            let step = index as f64 * STACK_STEP;
            let frame = NSRect::new(
                NSPoint::new(
                    origin.x - piece.size.width / 2.0 + step,
                    origin.y - piece.size.height / 2.0 + step,
                ),
                piece.size,
            );
            unsafe { item.setDraggingFrame_contents(frame, Some(&piece.image)) };
            item
        })
        .collect();
    let source = Source::alloc(mtm).set_ivars(SourceIvars {
        done: RefCell::new(Some(Box::new(done))),
    });
    let source: Retained<Source> = unsafe { msg_send![super(source), init] };
    RUNNING.set(Some(source.clone()));
    crate::state::window(view.id(), |window| {
        window.pointer.press = None;
        window.pointer.buttons = 0;
    });
    emit(
        view.id(),
        ShellEvent::Input(InputEvent::PointerCancel { contact: 0 }),
    );
    view.beginDraggingSessionWithItems_event_source(
        &NSArray::from_retained_slice(&items),
        &press,
        ProtocolObject::from_ref(&*source),
    );
    Ok(())
}
