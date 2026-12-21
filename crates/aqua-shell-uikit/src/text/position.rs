use objc2::rc::Retained;
use objc2::{define_class, msg_send, DefinedClass, MainThreadOnly};
use objc2_core_foundation::CGRect;
use objc2_foundation::{MainThreadMarker, NSObject};
use objc2_ui_kit::{NSWritingDirection, UITextPosition, UITextRange, UITextSelectionRect};

use super::client::Utf16Range;

define_class!(
    #[unsafe(super(UITextPosition, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaTextPosition"]
    #[ivars = usize]
    pub(crate) struct AquaTextPosition;
);

impl AquaTextPosition {
    pub(crate) fn new(mtm: MainThreadMarker, offset: usize) -> Retained<UITextPosition> {
        let this = Self::alloc(mtm).set_ivars(offset);
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        Retained::into_super(this)
    }
}

pub(crate) fn offset_of(position: Option<&UITextPosition>) -> Option<usize> {
    position.map(|position| {
        *position
            .downcast_ref::<AquaTextPosition>()
            .expect("invariant: UIKit hands back only the positions this view made")
            .ivars()
    })
}

define_class!(
    #[unsafe(super(UITextRange, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaTextRange"]
    #[ivars = Utf16Range]
    pub(crate) struct AquaTextRange;

    impl AquaTextRange {
        #[unsafe(method(isEmpty))]
        fn is_empty(&self) -> bool {
            self.ivars().len == 0
        }

        #[unsafe(method_id(start))]
        fn start(&self) -> Retained<UITextPosition> {
            AquaTextPosition::new(MainThreadMarker::from(self), self.ivars().start)
        }

        #[unsafe(method_id(end))]
        fn end(&self) -> Retained<UITextPosition> {
            AquaTextPosition::new(MainThreadMarker::from(self), self.ivars().end())
        }
    }
);

impl AquaTextRange {
    pub(crate) fn new(mtm: MainThreadMarker, range: Utf16Range) -> Retained<UITextRange> {
        let this = Self::alloc(mtm).set_ivars(range);
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        Retained::into_super(this)
    }
}

pub(crate) fn range_of(range: Option<&UITextRange>) -> Option<Utf16Range> {
    range.map(|range| {
        *range
            .downcast_ref::<AquaTextRange>()
            .expect("invariant: UIKit hands back only the ranges this view made")
            .ivars()
    })
}

pub(crate) struct SelectionSpan {
    rect: CGRect,
    direction: NSWritingDirection,
    starts: bool,
    ends: bool,
}

define_class!(
    #[unsafe(super(UITextSelectionRect, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaTextSelectionRect"]
    #[ivars = SelectionSpan]
    pub(crate) struct AquaTextSelectionRect;

    impl AquaTextSelectionRect {
        #[unsafe(method(rect))]
        fn rect(&self) -> CGRect {
            self.ivars().rect
        }

        #[unsafe(method(writingDirection))]
        fn writing_direction(&self) -> NSWritingDirection {
            self.ivars().direction
        }

        #[unsafe(method(containsStart))]
        fn contains_start(&self) -> bool {
            self.ivars().starts
        }

        #[unsafe(method(containsEnd))]
        fn contains_end(&self) -> bool {
            self.ivars().ends
        }

        #[unsafe(method(isVertical))]
        fn is_vertical(&self) -> bool {
            false
        }
    }
);

pub(crate) fn selection_rects(
    mtm: MainThreadMarker,
    rects: Vec<(CGRect, NSWritingDirection)>,
) -> Vec<Retained<UITextSelectionRect>> {
    let last = rects.len().saturating_sub(1);
    rects
        .into_iter()
        .enumerate()
        .map(|(index, (rect, direction))| {
            let this = AquaTextSelectionRect::alloc(mtm).set_ivars(SelectionSpan {
                rect,
                direction,
                starts: index == 0,
                ends: index == last,
            });
            let this: Retained<AquaTextSelectionRect> = unsafe { msg_send![super(this), init] };
            Retained::into_super(this)
        })
        .collect()
}
