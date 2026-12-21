use aqua_protocol::WindowId;
use aqua_shell::ShellEvent;
use aqua_shell_apple::looping::{callback_done, emit};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, MainThreadOnly};
use objc2_foundation::{
    MainThreadMarker, NSObjectProtocol, NSSet, NSUserActivity, NSUserActivityTypeBrowsingWeb,
};
use objc2_ui_kit::{
    UICoordinateSpace, UIInterfaceOrientation, UIOpenURLContext, UIResponder, UIScene,
    UISceneConnectionOptions, UISceneDelegate, UISceneSession, UITraitCollection,
    UIUserInterfaceStyle, UIWindow, UIWindowScene, UIWindowSceneDelegate,
};
use objc2_user_notifications::UNNotificationResponse;

use crate::state::{self, Connected};

define_class!(
    #[unsafe(super(UIResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaSceneDelegate"]
    pub(crate) struct SceneDelegate;

    unsafe impl NSObjectProtocol for SceneDelegate {}

    unsafe impl UIWindowSceneDelegate for SceneDelegate {
        #[unsafe(method(windowScene:didUpdateCoordinateSpace:interfaceOrientation:traitCollection:))]
        fn coordinates_changed(
            &self,
            _scene: &UIWindowScene,
            _space: &ProtocolObject<dyn UICoordinateSpace>,
            _orientation: UIInterfaceOrientation,
            _traits: &UITraitCollection,
        ) {
            for id in state::window_ids() {
                crate::window::refresh_metrics(id);
                emit(id, ShellEvent::DisplayChanged);
            }
            callback_done();
        }
    }

    unsafe impl UISceneDelegate for SceneDelegate {
        #[unsafe(method(scene:willConnectToSession:options:))]
        fn will_connect(
            &self,
            scene: &UIScene,
            _session: &UISceneSession,
            options: &UISceneConnectionOptions,
        ) {
            let Some(scene) = scene.downcast_ref::<UIWindowScene>() else {
                return;
            };
            state::set_scene(Some(Connected {
                scene: objc2::Message::retain(scene),
                foreground: false,
            }));
            let links: Option<Retained<NSSet<UIOpenURLContext>>> =
                unsafe { msg_send![options, URLContexts] };
            if let Some(links) = links {
                open_contexts(&links);
            }
            let activities: Option<Retained<NSSet<NSUserActivity>>> =
                unsafe { msg_send![options, userActivities] };
            if let Some(activities) = activities {
                activities.iter().for_each(|activity| continued(&activity));
            }
            let answered: Option<Retained<UNNotificationResponse>> =
                unsafe { msg_send![options, notificationResponse] };
            if let Some(answered) = answered {
                aqua_shell_apple::notifications::launched_with(&answered);
            }
            state::window_ids().into_iter().for_each(show);
            crate::prefs::changed();
            callback_done();
        }

        #[unsafe(method(sceneDidDisconnect:))]
        fn did_disconnect(&self, _scene: &UIScene) {
            state::set_scene(None);
            state::cover(true);
            for id in state::window_ids() {
                state::window(id, |window| window.native = None);
            }
            callback_done();
        }

        #[unsafe(method(sceneWillEnterForeground:))]
        fn will_enter_foreground(&self, _scene: &UIScene) {
            crate::app::returned_to_foreground();
            foreground(true);
            state::cover(false);
            callback_done();
        }

        #[unsafe(method(sceneDidEnterBackground:))]
        fn did_enter_background(&self, _scene: &UIScene) {
            foreground(false);
            crate::app::finish_in_background();
            state::cover(true);
            callback_done();
        }

        #[unsafe(method(sceneDidBecomeActive:))]
        fn did_become_active(&self, _scene: &UIScene) {
            focused(true);
            state::window_ids()
                .into_iter()
                .for_each(crate::window::resumed);
        }

        #[unsafe(method(sceneWillResignActive:))]
        fn will_resign_active(&self, _scene: &UIScene) {
            crate::input::keyboard::released_all(&state::window_ids());
            focused(false);
        }

        #[unsafe(method(scene:openURLContexts:))]
        fn open_url_contexts(&self, _scene: &UIScene, contexts: &NSSet<UIOpenURLContext>) {
            open_contexts(contexts);
            callback_done();
        }

        #[unsafe(method(scene:continueUserActivity:))]
        fn continue_activity(&self, _scene: &UIScene, activity: &NSUserActivity) {
            continued(activity);
            callback_done();
        }
    }
);

fn foreground(foreground: bool) {
    if let Some(connected) = state::scene() {
        state::set_scene(Some(Connected {
            foreground,
            ..connected
        }));
    }
}

fn focused(focused: bool) {
    for id in state::window_ids() {
        emit(id, ShellEvent::Focused(focused));
    }
    callback_done();
}

fn open_contexts(contexts: &NSSet<UIOpenURLContext>) {
    for context in contexts {
        if let Some(address) = context.URL().absoluteString() {
            state::open_link(address.to_string());
        }
    }
}

fn continued(activity: &NSUserActivity) {
    let browsing = &*activity.activityType() == unsafe { NSUserActivityTypeBrowsingWeb };
    let address = activity
        .webpageURL()
        .filter(|_| browsing)
        .and_then(|url| url.absoluteString());
    if let Some(address) = address {
        state::open_link(address.to_string());
    }
}

pub(crate) fn style(dark: bool) -> UIUserInterfaceStyle {
    match dark {
        true => UIUserInterfaceStyle::Dark,
        false => UIUserInterfaceStyle::Light,
    }
}

pub(crate) fn show(id: WindowId) {
    let Some(connected) = state::scene() else {
        return;
    };
    let mtm = MainThreadMarker::new().expect("invariant: scenes live on the main thread");
    let native: Retained<UIWindow> =
        UIWindow::initWithWindowScene(UIWindow::alloc(mtm), &connected.scene);
    let Some((controller, view)) = state::window(id, |window| {
        native.setOverrideUserInterfaceStyle(style(window.dark));
        window.native = Some(native.clone());
        (window.controller.clone(), window.view.clone())
    }) else {
        return;
    };
    native.setRootViewController(Some(&controller));
    native.makeKeyAndVisible();
    view.becomeFirstResponder();
    crate::insets::follow(mtm, id);
    crate::window::refresh_metrics(id);
    state::cover(!connected.foreground);
}
