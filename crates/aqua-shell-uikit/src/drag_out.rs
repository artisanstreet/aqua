use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::rc::Rc;

use aqua_core::{Point, Rect};
use aqua_protocol::WindowId;
use aqua_shell_apple::looping::callback_done;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, MainThreadOnly};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{MainThreadMarker, NSArray, NSData, NSItemProvider, NSString, NSURL};
use objc2_ui_kit::{
    UIBezierPath, UIDragDropSession, UIDragInteraction, UIDragItem, UIDragPreviewParameters,
    UIDragPreviewTarget, UIDragSession, UIDropOperation, UIEdgeInsetsZero, UIImage, UIInteraction,
    UITargetedDragPreview,
};

use crate::model::drag_out::prepare;
pub use crate::model::drag_out::{Content, DragError, Outcome};
use crate::view::AquaView;

pub type Completion = Box<dyn FnOnce(Result<Outcome, DragError>)>;

pub struct Offer {
    pub region: Rect,
    pub content: Content,
    pub done: Completion,
}

#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error("the drag source must be registered on the main thread")]
    WrongThread,
    #[error("cannot register a drag source on closed window {0:?}")]
    Closed(WindowId),
}

type Provider = Rc<dyn Fn(Point) -> Option<Offer>>;
type Session = ProtocolObject<dyn UIDragSession>;

struct Running {
    preview: Rect,
    done: Completion,
}

#[derive(Default)]
pub(crate) struct Source {
    interaction: OnceCell<Retained<UIDragInteraction>>,
    provider: RefCell<Option<Provider>>,
    running: RefCell<BTreeMap<NonNull<Session>, Running>>,
}

fn view(id: WindowId) -> Result<Retained<AquaView>, SourceError> {
    MainThreadMarker::new().ok_or(SourceError::WrongThread)?;
    crate::state::window(id, |window| window.view.clone()).ok_or(SourceError::Closed(id))
}

pub fn install(
    id: WindowId,
    offer: impl Fn(Point) -> Option<Offer> + 'static,
) -> Result<(), SourceError> {
    let view = view(id)?;
    let source = view.drag_source();
    source.provider.replace(Some(Rc::new(offer)));
    let interaction = source.interaction.get_or_init(|| {
        let interaction = UIDragInteraction::initWithDelegate(
            UIDragInteraction::alloc(MainThreadMarker::from(&*view)),
            ProtocolObject::from_ref(&*view),
        );
        let attached: &ProtocolObject<dyn UIInteraction> = ProtocolObject::from_ref(&*interaction);
        view.addInteraction(attached);
        interaction
    });
    interaction.setEnabled(true);
    Ok(())
}

pub fn clear(id: WindowId) -> Result<(), SourceError> {
    let view = view(id)?;
    let source = view.drag_source();
    source.provider.take();
    if let Some(interaction) = source.interaction.get() {
        interaction.setEnabled(false);
    }
    Ok(())
}

fn file(path: PathBuf) -> Result<Retained<NSItemProvider>, DragError> {
    let url = NSURL::from_file_path(&path).ok_or_else(|| DragError::InvalidPath(path.clone()))?;
    let provider =
        unsafe { NSItemProvider::initWithContentsOfURL(NSItemProvider::alloc(), Some(&url)) }
            .ok_or_else(|| DragError::Provider(path.clone()))?;
    if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
        provider.setSuggestedName(Some(&NSString::from_str(name)));
    }
    Ok(provider)
}

fn providers(content: Content) -> Result<Vec<Retained<NSItemProvider>>, DragError> {
    match content {
        Content::Files(paths) => paths.into_iter().map(file).collect(),
        Content::Text(text) => Ok(vec![NSItemProvider::initWithObject(
            NSItemProvider::alloc(),
            ProtocolObject::from_ref(&*NSString::from_str(&text)),
        )]),
        Content::PngImage(bytes) => {
            let image = UIImage::imageWithData(&NSData::with_bytes(&bytes))
                .ok_or(DragError::UnreadableImage)?;
            Ok(vec![NSItemProvider::initWithObject(
                NSItemProvider::alloc(),
                ProtocolObject::from_ref(&*image),
            )])
        }
    }
}

fn items(
    view: &AquaView,
    at: Point,
    region: Rect,
    content: Content,
) -> Result<(Rect, Retained<NSArray<UIDragItem>>), DragError> {
    let bounds = view.bounds();
    let viewport = Rect {
        x: bounds.origin.x as f32,
        y: bounds.origin.y as f32,
        w: bounds.size.width as f32,
        h: bounds.size.height as f32,
    };
    let preview = prepare(&content, at, region, viewport)?;
    let mtm = MainThreadMarker::from(view);
    let items: Vec<_> = providers(content)?
        .into_iter()
        .map(|provider| UIDragItem::initWithItemProvider(UIDragItem::alloc(mtm), &provider))
        .collect();
    Ok((preview, NSArray::from_retained_slice(&items)))
}

impl Source {
    pub(crate) fn begin(
        &self,
        view: &AquaView,
        session: &Session,
    ) -> Retained<NSArray<UIDragItem>> {
        let location = session.locationInView(view);
        let at = Point::new(location.x as f32, location.y as f32);
        let provider = self.provider.borrow().clone();
        let Some(Offer {
            region,
            content,
            done,
        }) = provider.and_then(|offer| offer(at))
        else {
            return NSArray::new();
        };
        match items(view, at, region, content) {
            Ok((preview, items)) => {
                let previous = self
                    .running
                    .borrow_mut()
                    .insert(NonNull::from(session), Running { preview, done });
                assert!(
                    previous.is_none(),
                    "invariant: a drag session begins once on window {:?}",
                    view.id()
                );
                items
            }
            Err(error) => {
                done(Err(error));
                callback_done();
                NSArray::new()
            }
        }
    }

    pub(crate) fn preview(
        &self,
        view: &AquaView,
        session: &Session,
    ) -> Option<Retained<UITargetedDragPreview>> {
        let region = self.running.borrow().get(&NonNull::from(session))?.preview;
        let visible = CGRect::new(
            CGPoint::new(f64::from(region.x), f64::from(region.y)),
            CGSize::new(f64::from(region.w), f64::from(region.h)),
        );
        let mtm = MainThreadMarker::from(view);
        let parameters = UIDragPreviewParameters::new(mtm);
        if let Some(snapshot) = view.resizableSnapshotViewFromRect_afterScreenUpdates_withCapInsets(
            visible,
            false,
            unsafe { UIEdgeInsetsZero },
        ) {
            let center = region.center();
            let target = UIDragPreviewTarget::initWithContainer_center(
                UIDragPreviewTarget::alloc(mtm),
                view,
                CGPoint::new(f64::from(center.x), f64::from(center.y)),
            );
            return Some(UITargetedDragPreview::initWithView_parameters_target(
                UITargetedDragPreview::alloc(mtm),
                &snapshot,
                &parameters,
                &target,
            ));
        }
        parameters.setVisiblePath(Some(&UIBezierPath::bezierPathWithRect(visible)));
        Some(UITargetedDragPreview::initWithView_parameters(
            UITargetedDragPreview::alloc(mtm),
            view,
            &parameters,
        ))
    }

    pub(crate) fn end(&self, session: &Session, operation: UIDropOperation) {
        let completed = self.running.borrow_mut().remove(&NonNull::from(session));
        if let Some(Running { done, .. }) = completed {
            done(match operation {
                UIDropOperation::Copy => Ok(Outcome::Copied),
                UIDropOperation::Cancel | UIDropOperation::Forbidden => Ok(Outcome::Cancelled),
                other => Err(DragError::Operation(other.0)),
            });
            callback_done();
        }
    }
}
