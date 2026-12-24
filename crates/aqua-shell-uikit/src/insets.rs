use std::cell::{Cell, RefCell};

use aqua_protocol::{ViewInsets, WindowId};
use aqua_shell::ShellEvent;
use aqua_shell_apple::looping::{callback_done, emit};
use objc2::rc::Retained;
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadOnly};
use objc2_core_foundation::CGRect;
use objc2_foundation::{
    MainThreadMarker, NSDictionary, NSNotification, NSNotificationCenter, NSNumber, NSObject,
    NSRunLoop, NSRunLoopCommonModes, NSString, NSValue,
};
use objc2_quartz_core::CADisplayLink;
use objc2_ui_kit::{
    NSValueUIGeometryExtensions, UIKeyboardAnimationCurveUserInfoKey,
    UIKeyboardAnimationDurationUserInfoKey, UIKeyboardFrameEndUserInfoKey,
    UIKeyboardWillChangeFrameNotification, UIKeyboardWillHideNotification, UIView,
    UIViewAnimationOptions,
};

struct Ivars {
    window: WindowId,
    probe: Retained<UIView>,
    latest_move: Cell<u64>,
    link: RefCell<Option<Retained<CADisplayLink>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaKeyboardObserver"]
    #[ivars = Ivars]
    struct KeyboardObserver;

    impl KeyboardObserver {
        #[unsafe(method(keyboardMoves:))]
        fn keyboard_moves(&self, notification: &NSNotification) {
            self.follow(notification, false);
        }

        #[unsafe(method(keyboardHides:))]
        fn keyboard_hides(&self, notification: &NSNotification) {
            self.follow(notification, true);
        }

        #[unsafe(method(step:))]
        fn step(&self, _link: &CADisplayLink) {
            self.report();
        }
    }
);

fn info<T: objc2::DowncastTarget>(details: &NSDictionary, key: &NSString) -> Option<Retained<T>> {
    details
        .objectForKey(key)
        .and_then(|value| value.downcast::<T>().ok())
}

impl KeyboardObserver {
    fn new(mtm: MainThreadMarker, window: WindowId, probe: Retained<UIView>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            window,
            probe,
            latest_move: Cell::new(0),
            link: RefCell::new(None),
        });
        unsafe { msg_send![super(this), init] }
    }

    fn follow(&self, notification: &NSNotification, hides: bool) {
        let Some(view) = crate::state::window(self.ivars().window, |window| window.view.clone())
        else {
            return;
        };
        let Some(details) = notification.userInfo() else {
            return;
        };
        let (frame, duration, curve) = unsafe {
            (
                info::<NSValue>(&details, UIKeyboardFrameEndUserInfoKey),
                info::<NSNumber>(&details, UIKeyboardAnimationDurationUserInfoKey),
                info::<NSNumber>(&details, UIKeyboardAnimationCurveUserInfoKey),
            )
        };
        if hides {
            crate::window::keyboard_hidden(self.ivars().window);
        }
        let height = match (hides, frame) {
            (false, Some(frame)) => {
                let on_screen: CGRect = unsafe { frame.CGRectValue() };
                let in_view = view.convertRect_fromView(on_screen, None);
                let bounds = view.bounds().size.height;
                let reaches_bottom = in_view.origin.y + in_view.size.height >= bounds - 1.0;
                match reaches_bottom {
                    true => (bounds - in_view.origin.y).clamp(0.0, bounds),
                    false => 0.0,
                }
            }
            (true, _) | (false, None) => 0.0,
        };
        let duration = duration.map_or(0.0, |duration| duration.as_f64());
        let curve = curve.map_or(0, |curve| curve.as_usize());
        let this_move = self.ivars().latest_move.get() + 1;
        self.ivars().latest_move.set(this_move);
        let probe = self.ivars().probe.clone();
        let mut target = probe.frame();
        target.size.height = height;
        if duration <= 0.0 {
            self.stop();
            probe.layer().removeAllAnimations();
            probe.setFrame(target);
            self.report_height(height);
            return;
        }
        self.start();
        let moved = block2::RcBlock::new(move || probe.setFrame(target));
        let observer = objc2::Message::retain(self);
        let settled = block2::RcBlock::new(move |_finished: objc2::runtime::Bool| {
            if observer.ivars().latest_move.get() == this_move {
                observer.stop();
                observer.report_height(height);
            }
        });
        UIView::animateWithDuration_delay_options_animations_completion(
            duration,
            0.0,
            UIViewAnimationOptions(curve << 16) | UIViewAnimationOptions::BeginFromCurrentState,
            &moved,
            Some(&settled),
            MainThreadMarker::from(self),
        );
    }

    fn start(&self) {
        let mut link = self.ivars().link.borrow_mut();
        if link.is_none() {
            let started =
                unsafe { CADisplayLink::displayLinkWithTarget_selector(self, sel!(step:)) };
            crate::window::pace(self.ivars().window, &started);
            unsafe {
                started.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes)
            };
            *link = Some(started);
        }
    }

    fn stop(&self) {
        if let Some(link) = self.ivars().link.borrow_mut().take() {
            link.invalidate();
        }
    }

    fn report(&self) {
        let layer = self.ivars().probe.layer();
        let shown: Option<Retained<objc2_quartz_core::CALayer>> =
            unsafe { msg_send![&*layer, presentationLayer] };
        let height = shown.map_or_else(
            || self.ivars().probe.frame().size.height,
            |shown| shown.bounds().size.height,
        );
        self.report_height(height);
    }

    fn report_height(&self, height: f64) {
        change(self.ivars().window, |insets| ViewInsets {
            keyboard: height,
            ..insets
        });
        callback_done();
    }
}

pub(crate) fn change(id: WindowId, next: impl FnOnce(ViewInsets) -> ViewInsets) {
    let changed = crate::state::window(id, |window| {
        let insets = next(window.reported.insets);
        let changed = window.reported.insets != insets;
        window.reported.insets = insets;
        changed.then_some(insets)
    });
    if let Some(insets) = changed.flatten() {
        emit(id, ShellEvent::InsetsChanged(insets));
    }
}

pub(crate) fn safe_area(id: WindowId, view: &UIView) {
    let safe = view.safeAreaInsets();
    change(id, |insets| ViewInsets {
        top: safe.top,
        right: safe.right,
        bottom: safe.bottom,
        left: safe.left,
        keyboard: insets.keyboard,
    });
}

thread_local! {
    static OBSERVERS: RefCell<std::collections::BTreeMap<WindowId, Retained<KeyboardObserver>>> =
        const { RefCell::new(std::collections::BTreeMap::new()) };
}

pub(crate) fn follow(mtm: MainThreadMarker, id: WindowId) {
    if OBSERVERS.with_borrow(|observers| observers.contains_key(&id)) {
        return;
    }
    let Some(view) = crate::state::window(id, |window| window.view.clone()) else {
        return;
    };
    let probe = UIView::new(mtm);
    probe.setUserInteractionEnabled(false);
    probe.setHidden(true);
    view.addSubview(&probe);
    let observer = KeyboardObserver::new(mtm, id, probe);
    let center = NSNotificationCenter::defaultCenter();
    unsafe {
        center.addObserver_selector_name_object(
            &observer,
            sel!(keyboardMoves:),
            Some(UIKeyboardWillChangeFrameNotification),
            None,
        );
        center.addObserver_selector_name_object(
            &observer,
            sel!(keyboardHides:),
            Some(UIKeyboardWillHideNotification),
            None,
        );
    }
    OBSERVERS.with_borrow_mut(|observers| observers.insert(id, observer));
    crate::posture::follow_hinge(id, &view);
}

pub(crate) fn forget(id: WindowId) {
    if let Some(observer) = OBSERVERS.with_borrow_mut(|observers| observers.remove(&id)) {
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(&observer) };
        observer.stop();
    }
}
