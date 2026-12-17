use aqua_protocol::WindowId;
use objc2::rc::Retained;
use objc2::{define_class, msg_send, DefinedClass, MainThreadOnly};
use objc2_foundation::{MainThreadMarker, NSObjectProtocol};
use objc2_ui_kit::{
    UIInterfaceOrientationMask, UIResponder, UIStatusBarStyle, UIView, UIViewController,
};

define_class!(
    #[unsafe(super(UIViewController, UIResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaViewController"]
    #[ivars = WindowId]
    pub(crate) struct AquaViewController;

    unsafe impl NSObjectProtocol for AquaViewController {}

    impl AquaViewController {
        #[unsafe(method(preferredStatusBarStyle))]
        fn preferred_status_bar_style(&self) -> UIStatusBarStyle {
            match crate::state::window(*self.ivars(), |window| window.dark) {
                Some(true) => UIStatusBarStyle::LightContent,
                Some(false) | None => UIStatusBarStyle::DarkContent,
            }
        }

        #[unsafe(method(supportedInterfaceOrientations))]
        fn supported_orientations(&self) -> UIInterfaceOrientationMask {
            UIInterfaceOrientationMask::All
        }

        #[unsafe(method(prefersHomeIndicatorAutoHidden))]
        fn prefers_home_indicator_hidden(&self) -> bool {
            false
        }

        #[unsafe(method(viewDidAppear:))]
        fn view_did_appear(&self, animated: bool) {
            let _: () = unsafe { msg_send![super(self), viewDidAppear: animated] };
            let access = crate::state::window(*self.ivars(), |window| window.access.clone());
            if let Some(access) = access.flatten() {
                access.appeared();
            }
        }
    }
);

impl AquaViewController {
    pub(crate) fn new(mtm: MainThreadMarker, id: WindowId, view: &UIView) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(id);
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setView(Some(view));
        this
    }
}

fn topmost(root: Retained<UIViewController>) -> Retained<UIViewController> {
    match root.presentedViewController() {
        Some(next) => topmost(next),
        None => root,
    }
}

pub(crate) fn presenter() -> Option<Retained<UIViewController>> {
    let id = crate::state::front()?;
    crate::state::window(id, |window| Retained::into_super(window.controller.clone())).map(topmost)
}

pub(crate) fn anchor() -> Option<Retained<objc2_foundation::NSObject>> {
    let id = crate::state::front()?;
    crate::state::window(id, |window| window.native.clone())
        .flatten()
        .map(|native| native.into_super().into_super().into_super())
}

pub(crate) fn present(_mtm: MainThreadMarker, sheet: &UIViewController) {
    let Some(presenter) = presenter() else {
        return;
    };
    if let Some(popover) = sheet.popoverPresentationController()
        && let Some(view) = presenter.view()
    {
        popover.setSourceView(Some(&view));
        popover.setSourceRect(view.bounds());
    }
    presenter.presentViewController_animated_completion(sheet, true, None);
}
