use std::ptr::NonNull;

use aqua_protocol::WindowId;
use aqua_shell::ShellEvent;
use aqua_shell_apple::looping::{callback_done, emit};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{msg_send, AnyThread};
use objc2_foundation::{ns_string, NSDictionary, NSError, NSString, NSUserActivity};
use objc2_ui_kit::{UIApplication, UISceneSession};

use crate::model::scenes::{Command, SceneSupport, SessionId};
use crate::state;

fn application() -> Retained<UIApplication> {
    UIApplication::sharedApplication(crate::window::marker())
}

pub(crate) fn detect_support(application: &UIApplication) {
    let support = match application.supportsMultipleScenes() {
        true => SceneSupport::Multiple,
        false => SceneSupport::Single,
    };
    state::scenes(|scenes| *scenes = crate::model::scenes::Scenes::new(support));
}

fn activity(id: WindowId) -> Retained<NSUserActivity> {
    let activity = NSUserActivity::initWithActivityType(
        NSUserActivity::alloc(),
        ns_string!("dev.aqua.window"),
    );
    let number = NSString::from_str(&id.raw().to_string());
    let info = NSDictionary::from_slices(&[ns_string!("window")], &[&*number]);
    let _: () = unsafe { msg_send![&activity, setUserInfo: &*info] };
    activity
}

pub(crate) fn asked_window(activity: &NSUserActivity) -> Option<WindowId> {
    if &*activity.activityType() != ns_string!("dev.aqua.window") {
        return None;
    }
    let info: Option<Retained<NSDictionary<NSString, AnyObject>>> =
        unsafe { msg_send![activity, userInfo] };
    let number = info?
        .objectForKey(ns_string!("window"))?
        .downcast::<NSString>()
        .ok()?;
    number.to_string().parse().ok().and_then(WindowId::new)
}

#[expect(
    deprecated,
    reason = "the replacement needs iOS 17 and takes the same session and activity"
)]
fn request_activation(
    session: Option<&UISceneSession>,
    activity: Option<&NSUserActivity>,
    failed: impl Fn(String) + Send + Clone + 'static,
) {
    let failed = RcBlock::new(move |error: NonNull<NSError>| {
        let reason = unsafe { error.as_ref() }.localizedDescription().to_string();
        let failed = failed.clone();
        dispatch2::DispatchQueue::main().exec_async(move || {
            failed(reason);
            callback_done();
        });
    });
    application().requestSceneSessionActivation_userActivity_options_errorHandler(
        session,
        activity,
        None,
        Some(&failed),
    );
}

fn reactivate(id: SessionId) {
    if let Some(session) = state::session(&id) {
        request_activation(Some(&session), None, move |reason| {
            eprintln!("aqua: iOS did not bring scene {} forward: {reason}", id.0);
        });
    }
}

fn close(id: SessionId) {
    let Some(session) = state::session(&id) else {
        return;
    };
    let failed = RcBlock::new(move |error: NonNull<NSError>| {
        let reason = unsafe { error.as_ref() }.localizedDescription();
        eprintln!("aqua: iOS did not close scene {}: {reason}", id.0);
    });
    application().requestSceneSessionDestruction_options_errorHandler(
        &session,
        None,
        Some(&failed),
    );
}

pub(crate) fn run(command: Command) {
    match command {
        Command::Place { window, session } => crate::scene::place(window, &session),
        Command::Request(window) => {
            request_activation(None, Some(&activity(window)), move |reason| {
                eprintln!("aqua: iOS refused a scene for window {window:?}: {reason}");
                if let Some(command) = state::scenes(|scenes| scenes.refused(window)) {
                    run(command);
                }
            });
        }
        Command::Reactivate(session) => reactivate(session),
        Command::Close(session) => close(session),
        Command::AskToClose(window) => emit(window, ShellEvent::CloseRequested),
    }
}

pub(crate) fn discarded(session: &UISceneSession) {
    let id = crate::scene::session_id(session);
    state::scenes(|scenes| scenes.discarded(&id))
        .into_iter()
        .for_each(run);
    state::disconnect(&id);
    state::forget_session(&id);
}
