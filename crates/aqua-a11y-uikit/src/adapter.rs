use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::Arc;

use accesskit_ios::{Adapter, QueuedEvents, TextPosition, TextRange};
use aqua_a11y::accesskit::{NodeId as AkNodeId, TreeId};
use aqua_a11y::{
    A11yBridge, BridgeActionHandler, BridgeActivationHandler, BridgeDeactivationHandler,
    Connection, WakeFn,
};
use aqua_protocol::{A11yActionRequest, AccessTreeUpdate};
use aqua_shell_uikit::{AccessHooks, Window};
use objc2_foundation_legacy::{CGPoint, MainThreadMarker};
use objc2_legacy::rc::Retained;
use objc2_legacy::runtime::AnyObject;
use objc2_legacy::Message;

use crate::link::{LinkChange, LinkEvent, TextLink};

#[derive(Clone)]
struct EditingView(Retained<AnyObject>);

impl EditingView {
    unsafe fn retain(view: NonNull<c_void>) -> Self {
        Self(
            unsafe { Retained::retain(view.as_ptr().cast::<AnyObject>()) }
                .expect("invariant: the editing view pointer is never null"),
        )
    }

    fn pointer(&self) -> *mut c_void {
        Retained::as_ptr(&self.0).cast_mut().cast()
    }
}

impl PartialEq for EditingView {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(Retained::as_ptr(&self.0), Retained::as_ptr(&other.0))
    }
}

impl Eq for EditingView {}

type EditingLink = TextLink<EditingView, AkNodeId>;

fn raise(events: Option<QueuedEvents>) {
    if let Some(events) = events {
        events.raise();
    }
}

fn main_thread() -> MainThreadMarker {
    MainThreadMarker::new().expect("invariant: UIKit calls accessibility hooks on the main thread")
}

fn handed_over<T: Message>(object: Retained<T>) -> NonNull<c_void> {
    NonNull::new(Retained::into_raw(object).cast())
        .expect("invariant: a retained Objective-C object is never null")
}

struct Shared {
    adapter: Adapter,
    bridge: Arc<A11yBridge>,
    link: RefCell<EditingLink>,
}

impl Shared {
    fn step(&self, event: LinkEvent<EditingView, AkNodeId>) {
        let (next, change) = self.link.borrow().step(event);
        self.link.replace(next);
        match change {
            LinkChange::Keep => {}
            LinkChange::Link(view, node) => unsafe {
                self.adapter
                    .set_text_input_view(view.pointer(), node, TreeId::ROOT)
            },
            LinkChange::Unlink => self.adapter.clear_text_input_view(),
        }
    }
}

struct Hooks {
    shared: Rc<Shared>,
}

unsafe impl AccessHooks for Hooks {
    fn is_element(&self) -> bool {
        self.shared.adapter.is_accessibility_element()
    }

    fn elements(&self) -> *mut c_void {
        self.shared.adapter.accessibility_elements().cast()
    }

    fn hit_test(&self, (x, y): (f64, f64)) -> *mut c_void {
        self.shared.adapter.hit_test(CGPoint::new(x, y)).cast()
    }

    fn appeared(&self) {
        raise(self.shared.adapter.view_did_appear());
    }

    unsafe fn editing(&self, view: Option<NonNull<c_void>>) {
        let event = match view {
            Some(view) => LinkEvent::Began(
                unsafe { EditingView::retain(view) },
                self.shared.bridge.editing_focus(),
            ),
            None => LinkEvent::Ended,
        };
        self.shared.step(event);
    }

    fn editing_focused(&self) {
        raise(self.shared.adapter.redirect_accessibility_focus());
    }

    unsafe fn tokenizer(&self, view: NonNull<c_void>) -> NonNull<c_void> {
        handed_over(unsafe { self.shared.adapter.text_tokenizer(view.as_ptr()) })
    }

    fn text_position(&self, offset: usize) -> NonNull<c_void> {
        handed_over(TextPosition::new(main_thread(), offset))
    }

    fn text_range(&self, start: usize, end: usize) -> NonNull<c_void> {
        handed_over(TextRange::new(main_thread(), start..end))
    }

    unsafe fn text_offset(&self, position: NonNull<c_void>) -> Option<usize> {
        TextPosition::index(unsafe { position.cast().as_ref() })
    }

    unsafe fn text_span(&self, range: NonNull<c_void>) -> Option<(usize, usize)> {
        TextRange::range(unsafe { range.cast().as_ref() }).map(|range| (range.start, range.end))
    }

    fn dismissible(&self) -> bool {
        self.shared.bridge.focus_in_modal()
    }
}

pub struct UiAccessAdapter {
    window: Window,
    shared: Rc<Shared>,
}

impl UiAccessAdapter {
    pub fn attach(window: Window, waker: WakeFn) -> Self {
        let view = window.view_pointer().unwrap_or_else(|| {
            panic!(
                "invariant: window {:?} has a view when accessibility attaches",
                window.id()
            )
        });
        let bridge = A11yBridge::new(waker);
        let adapter = unsafe {
            Adapter::new(
                view.as_ptr(),
                BridgeActivationHandler::new(bridge.clone()),
                BridgeActionHandler::new(bridge.clone()),
                BridgeDeactivationHandler::new(bridge.clone()),
            )
        };
        let shared = Rc::new(Shared {
            adapter,
            bridge,
            link: RefCell::new(TextLink::Idle),
        });
        window.set_access_hooks(Some(Rc::new(Hooks {
            shared: shared.clone(),
        })));
        Self { window, shared }
    }

    pub fn connection(&self) -> Connection {
        self.shared.bridge.connection()
    }

    pub fn missed_change(&self) {
        self.shared.bridge.missed_change();
    }

    pub fn epoch(&self) -> u64 {
        self.shared.bridge.epoch()
    }

    pub fn apply(&mut self, update: &AccessTreeUpdate) {
        if let Some(snapshot) = self.shared.bridge.snapshot(update) {
            raise(self.shared.adapter.update_if_active(|| snapshot));
        }
        self.shared
            .step(LinkEvent::Focused(self.shared.bridge.editing_focus()));
    }

    pub fn drain_actions(&self) -> Vec<A11yActionRequest> {
        self.shared.bridge.drain_actions()
    }
}

impl Drop for UiAccessAdapter {
    fn drop(&mut self) {
        self.window.set_access_hooks(None);
    }
}
