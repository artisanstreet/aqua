use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::sync::Arc;

use aqua_portal::testing::PrivateBus;
use aqua_protocol::{prefs::SystemPrefs, AquaWindowId, LogicalSize, ObservedWindowState};
use aqua_shell::notifications::{Notification, NotificationAction, NotificationResponse};

use crate::images::{ImageAssets, ManagedUiApp};
use crate::services::{install, Platform};
use crate::{Aqua, Config, Scope, UiApp, Window};

#[path = "../../../aqua-portal/tests/support/mod.rs"]
mod desktop;

const APP: &str = "AQUA_TEST_NOTIFYING_APP";

#[test]
fn choosing_a_notification_action_reaches_the_app() {
    if std::env::var_os(APP).is_some() {
        return notify_and_wait_for_the_answer();
    }
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let (server, events) = desktop::freedesktop_notifications(&bus, false);
    let app = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "--nocapture",
            "services::notifications::tests::choosing_a_notification_action_reaches_the_app",
        ])
        .env(APP, "1")
        .env("DBUS_SESSION_BUS_ADDRESS", bus.address())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Ok(desktop::Event::Notified { id, actions, .. }) = events.recv_timeout(desktop::WAIT) {
        let chosen = actions
            .chunks(2)
            .find(|action| action[1] == "Open log")
            .expect("the notification offers its action");
        server.emit(
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "ActionInvoked",
            &(id, chosen[0].as_str()),
        );
    }
    let answered = app.wait_with_output().unwrap();
    let report = String::from_utf8_lossy(&answered.stdout);
    assert!(
        answered.status.success() && report.contains("1 passed"),
        "{report}{}",
        String::from_utf8_lossy(&answered.stderr)
    );
}

fn notify_and_wait_for_the_answer() {
    let prefs = SystemPrefs::fallback();
    let config = Config::new("com.artisanstreet.Test")
        .window(Window::new().title("Notifying app"))
        .resolve(&prefs)
        .unwrap();
    let mut aqua = Aqua::new(config.runtime.clone()).unwrap();
    let mut ui = UiApp::new(aqua.fonts().clone(), aqua.runs().clone());
    install(ui.scope(), &config, &prefs);
    let platform: Platform = Scope(ui.scope().clone()).platform();
    ui.mount(|_| crate::ui::Text::new("notifying").build())
        .unwrap();
    let mut app = ManagedUiApp::new(ui, ImageAssets::default());
    let id = aqua.add_headless_window(ObservedWindowState::new(
        AquaWindowId::new(1).unwrap(),
        "Notifying app".into(),
        LogicalSize::new(320.0, 200.0),
    ));
    let (woken, wakes) = channel();
    let woken = std::sync::Mutex::new(woken);
    aqua.inbox().set_waker(Some(Arc::new(move || {
        woken.lock().unwrap().send(()).unwrap()
    })));
    aqua.dispatch_start(&mut app, id);
    let (answer, answers) = channel();
    let notifications = platform.notifications();
    notifications.on_response(move |response| answer.send(response).unwrap());
    let mut notification = Notification::new("Build finished").tag("build-1");
    notification.actions.push(NotificationAction {
        id: "open-log".into(),
        label: "Open log".into(),
    });
    notifications.send(notification).unwrap();
    let answered = loop {
        aqua.pump_inbox(&mut app);
        if let Ok(response) = answers.try_recv() {
            break response;
        }
        wakes
            .recv_timeout(desktop::WAIT)
            .expect("the answer wakes the app");
    };
    assert_eq!(
        answered,
        NotificationResponse {
            tag: "build-1".into(),
            action_id: Some("open-log".into()),
        }
    );
}
