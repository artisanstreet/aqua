use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::{define_class, msg_send, DefinedClass, MainThreadOnly};
use objc2_core_foundation::CGRect;
use objc2_foundation::{MainThreadMarker, NSArray, NSCopying, NSObjectProtocol};
use objc2_ui_kit::{
    UICoordinateSpace, UIResponder, UITextCursorView, UITextSelectionHighlightView,
    UITextSelectionRect, UIView,
};

define_class!(
    #[unsafe(super(UIView, UIResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaHiddenCaret"]
    pub(super) struct HiddenCaret;

    unsafe impl NSObjectProtocol for HiddenCaret {}

    unsafe impl UICoordinateSpace for HiddenCaret {}

    unsafe impl UITextCursorView for HiddenCaret {
        #[unsafe(method(isBlinking))]
        fn is_blinking(&self) -> bool {
            false
        }

        #[unsafe(method(setBlinking:))]
        fn set_blinking(&self, _blinking: bool) {}

        #[unsafe(method(resetBlinkAnimation))]
        fn reset_blink(&self) {}
    }
);

impl HiddenCaret {
    pub(super) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), initWithFrame: CGRect::ZERO] }
    }
}

pub(super) struct Rects(RefCell<Retained<NSArray<UITextSelectionRect>>>);

define_class!(
    #[unsafe(super(UIView, UIResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaHiddenHighlight"]
    #[ivars = Rects]
    pub(super) struct HiddenHighlight;

    unsafe impl NSObjectProtocol for HiddenHighlight {}

    unsafe impl UICoordinateSpace for HiddenHighlight {}

    unsafe impl UITextSelectionHighlightView for HiddenHighlight {
        #[unsafe(method_id(selectionRects))]
        fn rects(&self) -> Retained<NSArray<UITextSelectionRect>> {
            self.ivars().0.borrow().clone()
        }

        #[unsafe(method(setSelectionRects:))]
        fn set_rects(&self, rects: &NSArray<UITextSelectionRect>) {
            *self.ivars().0.borrow_mut() = rects.copy();
        }
    }
);

impl HiddenHighlight {
    pub(super) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let rects = Rects(RefCell::new(NSArray::new()));
        let this = Self::alloc(mtm).set_ivars(rects);
        unsafe { msg_send![super(this), initWithFrame: CGRect::ZERO] }
    }
}
