use aqua_protocol::WindowId;
use aqua_shell::ShellEvent;
use aqua_shell_apple::looping::{callback_done, emit};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, MainThreadOnly, Message};
use objc2_foundation::{
    MainThreadMarker, NSObjectProtocol, NSSet, NSString, NSUserActivity,
    NSUserActivityTypeBrowsingWeb,
};
use objc2_ui_kit::{
    UICoordinateSpace, UIInterfaceOrientation, UIOpenURLContext, UIResponder, UIScene,
    UISceneConnectionOptions, UISceneDelegate, UISceneSession, UITraitCollection,
    UIUserInterfaceStyle, UIWindow, UIWindowScene, UIWindowSceneDelegate,
};
use objc2_user_notifications::UNNotificationResponse;

use crate::model::scenes::SessionId;
use crate::state;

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
            scene: &UIWindowScene,
            _space: &ProtocolObject<dyn UICoordinateSpace>,
            _orientation: UIInterfaceOrientation,
            _traits: &UITraitCollection,
        ) {
            for id in windows_on(scene) {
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
            session: &UISceneSession,
            options: &UISceneConnectionOptions,
        ) {
            let Some(scene) = scene.downcast_ref::<UIWindowScene>() else {
                return;
            };
            let id = session_id(session);
            state::connect(id.clone(), session.retain(), scene.retain());
            let links: Option<Retained<NSSet<UIOpenURLContext>>> =
                unsafe { msg_send![options, URLContexts] };
            if let Some(links) = links {
                open_contexts(&links);
            }
            let activities: Option<Retained<NSSet<NSUserActivity>>> =
                unsafe { msg_send![options, userActivities] };
            let asked = activities.as_ref().and_then(|activities| {
                activities
                    .iter()
                    .find_map(|activity| crate::multi::asked_window(&activity))
            });
            if let Some(activities) = activities {
                activities.iter().for_each(|activity| continued(&activity));
            }
            let answered: Option<Retained<UNNotificationResponse>> =
                unsafe { msg_send![options, notificationResponse] };
            if let Some(answered) = answered {
                aqua_shell_apple::notifications::launched_with(&answered);
            }
            state::scenes(|scenes| scenes.connected(id, asked))
                .into_iter()
                .for_each(crate::multi::run);
            crate::prefs::changed();
            callback_done();
        }

        #[unsafe(method(sceneDidDisconnect:))]
        fn did_disconnect(&self, scene: &UIScene) {
            let session = session_id(&scene.session());
            let sleeping = state::scenes(|scenes| scenes.disconnected(&session));
            state::disconnect(&session);
            state::cover(&sleeping, true);
            for id in sleeping {
                state::window(id, |window| window.native = None);
            }
            callback_done();
        }

        #[unsafe(method(sceneWillEnterForeground:))]
        fn will_enter_foreground(&self, scene: &UIScene) {
            crate::app::returned_to_foreground();
            state::set_foreground(&session_id(&scene.session()), true);
            state::cover(&windows_on(scene), false);
            callback_done();
        }

        #[unsafe(method(sceneDidEnterBackground:))]
        fn did_enter_background(&self, scene: &UIScene) {
            state::set_foreground(&session_id(&scene.session()), false);
            if !state::any_foreground() {
                crate::app::finish_in_background();
            }
            state::cover(&windows_on(scene), true);
            callback_done();
        }

        #[unsafe(method(sceneDidBecomeActive:))]
        fn did_become_active(&self, scene: &UIScene) {
            let windows = windows_on(scene);
            if let Some(front) = windows.last() {
                state::set_active(*front);
            }
            focused(&windows, true);
            windows.into_iter().for_each(crate::window::resumed);
        }

        #[unsafe(method(sceneWillResignActive:))]
        fn will_resign_active(&self, scene: &UIScene) {
            let windows = windows_on(scene);
            crate::input::keyboard::released_all(&windows);
            focused(&windows, false);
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

pub(crate) fn session_id(session: &UISceneSession) -> SessionId {
    SessionId(session.persistentIdentifier().to_string())
}

fn windows_on(scene: &UIScene) -> Vec<WindowId> {
    let session = session_id(&scene.session());
    state::scenes(|scenes| scenes.windows_on(&session))
}

fn focused(windows: &[WindowId], focused: bool) {
    for id in windows {
        emit(*id, ShellEvent::Focused(focused));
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

pub(crate) fn place(id: WindowId, session: &SessionId) {
    let Some(connected) = state::connected(session) else {
        return;
    };
    let mtm = MainThreadMarker::new().expect("invariant: scenes live on the main thread");
    let Some((existing, dark, title, controller, view)) = state::window(id, |window| {
        (
            window.native.clone(),
            window.dark,
            window.title.clone(),
            window.controller.clone(),
            window.view.clone(),
        )
    }) else {
        return;
    };
    let native = existing.unwrap_or_else(|| {
        let native: Retained<UIWindow> =
            UIWindow::initWithWindowScene(UIWindow::alloc(mtm), &connected.scene);
        native.setOverrideUserInterfaceStyle(style(dark));
        native.setRootViewController(Some(&controller));
        native
    });
    state::window(id, |window| window.native = Some(native.clone()));
    connected.scene.setTitle(Some(&NSString::from_str(&title)));
    native.makeKeyAndVisible();
    view.becomeFirstResponder();
    crate::insets::follow(mtm, id);
    crate::window::refresh_metrics(id);
    state::cover(&[id], !connected.foreground);
}
