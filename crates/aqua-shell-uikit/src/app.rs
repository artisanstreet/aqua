use std::cell::{Cell, RefCell};

use aqua_shell::Handler;
use aqua_shell_apple::looping::{self, Platform};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, ClassType, MainThreadOnly};
use objc2_foundation::{
    ns_string, MainThreadMarker, NSData, NSDictionary, NSError, NSObjectProtocol, NSSet, NSString,
};
use objc2_ui_kit::{
    UIApplication, UIApplicationDelegate, UIApplicationLaunchOptionsKey,
    UIBackgroundTaskIdentifier, UIBackgroundTaskInvalid, UIResponder, UISceneConfiguration,
    UISceneConnectionOptions, UISceneSession,
};

use crate::scene::SceneDelegate;

type Start = Box<dyn FnOnce() -> Result<Box<dyn Handler>, String>>;

thread_local! {
    static START: RefCell<Option<Start>> = const { RefCell::new(None) };
    static BACKGROUND: Cell<Option<UIBackgroundTaskIdentifier>> = const { Cell::new(None) };
}

define_class!(
    #[unsafe(super(UIResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaAppDelegate"]
    struct AppDelegate;

    unsafe impl NSObjectProtocol for AppDelegate {}

    unsafe impl UIApplicationDelegate for AppDelegate {
        #[unsafe(method(application:didFinishLaunchingWithOptions:))]
        fn did_finish_launching(
            &self,
            application: &UIApplication,
            _options: Option<&NSDictionary<UIApplicationLaunchOptionsKey, AnyObject>>,
        ) -> bool {
            crate::multi::detect_support(application);
            let start = START
                .take()
                .expect("invariant: UIKit launches the application once");
            match start() {
                Ok(handler) => {
                    looping::begin(handler)
                        .expect("invariant: nothing else runs the loop in a UIKit process");
                    true
                }
                Err(message) => panic!("aqua could not start its window: {message}"),
            }
        }

        #[unsafe(method(application:didRegisterForRemoteNotificationsWithDeviceToken:))]
        fn registered(&self, _application: &UIApplication, token: &NSData) {
            crate::push::registered(token);
        }

        #[unsafe(method(application:didFailToRegisterForRemoteNotificationsWithError:))]
        fn registration_failed(&self, _application: &UIApplication, error: &NSError) {
            crate::push::failed(error);
        }

        #[unsafe(method_id(application:configurationForConnectingSceneSession:options:))]
        fn configuration_for_session(
            &self,
            _application: &UIApplication,
            session: &UISceneSession,
            _options: &UISceneConnectionOptions,
        ) -> Retained<UISceneConfiguration> {
            let configuration = UISceneConfiguration::configurationWithName_sessionRole(
                Some(ns_string!("Aqua")),
                &session.role(),
                MainThreadMarker::from(self),
            );
            unsafe { configuration.setDelegateClass(Some(SceneDelegate::class())) };
            configuration
        }

        #[unsafe(method(application:didDiscardSceneSessions:))]
        fn discarded_sessions(
            &self,
            _application: &UIApplication,
            sessions: &NSSet<UISceneSession>,
        ) {
            sessions
                .iter()
                .for_each(|session| crate::multi::discarded(&session));
            looping::callback_done();
        }
    }
);

fn install() {
    looping::install(Platform {
        redraw_pending: crate::state::redraw_pending,
        take_redraws: crate::state::take_redraws,
        stop: || {
            looping::finish();
            panic!("invariant: an iOS application never ends its own loop");
        },
    });
}

pub fn launch<H: Handler>(start: impl FnOnce() -> Result<H, String> + 'static) -> ! {
    let mtm = MainThreadMarker::new().expect("invariant: UIKit launches from the main thread");
    install();
    START.set(Some(Box::new(move || {
        start().map(|handler| Box::new(handler) as Box<dyn Handler>)
    })));
    let delegate = NSString::from_class(AppDelegate::class());
    UIApplication::main(None, Some(&delegate), mtm)
}

fn end_background_task() {
    if let Some(task) = BACKGROUND.take() {
        UIApplication::sharedApplication(crate::window::marker()).endBackgroundTask(task);
    }
}

pub(crate) fn finish_in_background() {
    end_background_task();
    let application = UIApplication::sharedApplication(crate::window::marker());
    let expired = RcBlock::new(end_background_task);
    let task = application.beginBackgroundTaskWithExpirationHandler(Some(&expired));
    if task != unsafe { UIBackgroundTaskInvalid } {
        BACKGROUND.set(Some(task));
    }
}

pub(crate) fn returned_to_foreground() {
    end_background_task();
}
