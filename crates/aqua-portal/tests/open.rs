#![cfg(target_os = "linux")]

mod support;

use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aqua_portal::open::{OpenError, OpenTarget, Origin};
use aqua_portal::prefs::Preferences;
use aqua_protocol::ColorScheme;
use support::{desktop, file_manager, next, Desktop, Event, Setting, PORTAL_PATH, WAIT};

fn scratch_file(bus: &aqua_portal::testing::PrivateBus, name: &str) -> std::path::PathBuf {
    let path = bus.dir().join(name);
    std::fs::write(&path, b"aqua").unwrap();
    std::fs::canonicalize(path).unwrap()
}

#[test]
fn opening_a_url_calls_open_uri_with_the_exported_parent() {
    let Some(bus) = support::bus() else { return };
    let (_portal, events) = desktop(
        &bus,
        Desktop {
            open_uri: Some(true),
            ..Desktop::default()
        },
    );
    let origin = Origin::wayland("exported-7").with_activation_token("token-3");
    OpenTarget::url("https://example.com/a?b=c")
        .unwrap()
        .execute_on(&bus.bus(), &origin)
        .unwrap();
    assert_eq!(
        next(&events),
        Event::OpenUri {
            parent: "wayland:exported-7".into(),
            uri: "https://example.com/a?b=c".into(),
            token: Some("token-3".into()),
        }
    );
}

#[test]
fn opening_a_path_passes_a_descriptor_for_that_file() {
    let Some(bus) = support::bus() else { return };
    let (_portal, events) = desktop(
        &bus,
        Desktop {
            open_uri: Some(true),
            ..Desktop::default()
        },
    );
    let file = scratch_file(&bus, "notes.txt");
    OpenTarget::path(&file)
        .unwrap()
        .execute_on(&bus.bus(), &Origin::default())
        .unwrap();
    assert_eq!(
        next(&events),
        Event::OpenFile {
            parent: String::new(),
            path: file,
        }
    );
}

#[test]
fn revealing_a_file_calls_open_directory_with_an_fd() {
    let Some(bus) = support::bus() else { return };
    let (_portal, events) = desktop(
        &bus,
        Desktop {
            open_uri: Some(true),
            ..Desktop::default()
        },
    );
    let file = scratch_file(&bus, "report.pdf");
    OpenTarget::reveal(&file)
        .unwrap()
        .execute_on(&bus.bus(), &Origin::wayland("parent-1"))
        .unwrap();
    assert_eq!(
        next(&events),
        Event::OpenDirectory {
            parent: "wayland:parent-1".into(),
            path: file,
        }
    );
}

#[test]
fn without_open_directory_revealing_asks_the_file_manager_to_show_the_item() {
    let Some(bus) = support::bus() else { return };
    let (_portal, portal_events) = desktop(
        &bus,
        Desktop {
            open_uri: Some(false),
            ..Desktop::default()
        },
    );
    let (_manager, events) = file_manager(&bus);
    let file = scratch_file(&bus, "with space.txt");
    OpenTarget::reveal(&file)
        .unwrap()
        .execute_on(&bus.bus(), &Origin::default())
        .unwrap();
    assert_eq!(
        next(&events),
        Event::ShowItems {
            uris: vec![url::Url::from_file_path(&file).unwrap().to_string()],
            startup: String::new(),
        }
    );
    assert!(portal_events.try_recv().is_err());
}

#[test]
fn without_any_desktop_service_opening_and_revealing_report_unsupported() {
    let Some(bus) = support::bus() else { return };
    let file = scratch_file(&bus, "lonely.txt");
    let session = bus.bus();
    for target in [
        OpenTarget::url("https://example.com").unwrap(),
        OpenTarget::path(&file).unwrap(),
        OpenTarget::reveal(&file).unwrap(),
    ] {
        assert!(matches!(
            target.execute_on_wait(&session, &Origin::default(), WAIT),
            Err(OpenError::Unsupported(_))
        ));
    }
}

#[test]
fn hung_open_uri_returns_immediately_and_does_not_block_setting_signals() {
    let Some(bus) = support::bus() else { return };
    let (portal, events) = desktop(
        &bus,
        Desktop {
            settings: Some(vec![(
                "org.freedesktop.appearance",
                "color-scheme",
                Setting::Unsigned(2),
            )]),
            open_uri: Some(true),
            hung_open_uri: true,
            ..Desktop::default()
        },
    );
    let session = bus.bus();
    let (woken, wake_seen) = channel();
    let preferences = Preferences::start_on(
        &session,
        Arc::new(move || {
            let _ = woken.send(());
        }),
    );
    assert!(preferences.wait_settled(WAIT));
    wake_seen
        .recv_timeout(WAIT)
        .expect("initial ReadAll wakes once");

    let started = Instant::now();
    OpenTarget::url("https://example.com/slow")
        .unwrap()
        .dispatch(&session, &Origin::default(), |_| {})
        .unwrap();
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(10),
        "dispatch blocked the UI thread for {elapsed:?}"
    );

    // Wait until the hung OpenURI call is actually in flight on the mock portal.
    assert!(matches!(next(&events), Event::OpenUri { .. }));

    // While OpenURI is hung on the worker, SettingChanged must still be delivered promptly.
    portal.emit(
        PORTAL_PATH,
        "org.freedesktop.portal.Settings",
        "SettingChanged",
        &(
            "org.freedesktop.appearance",
            "color-scheme",
            Setting::Unsigned(1).value(),
        ),
    );
    wake_seen
        .recv_timeout(Duration::from_millis(500))
        .expect("SettingChanged is not blocked by a hung OpenURI call");
    assert_eq!(preferences.system().theme, ColorScheme::Dark);
}

#[test]
fn missing_file_paths_fail_synchronously_before_dispatch() {
    let Some(bus) = support::bus() else { return };
    let file = scratch_file(&bus, "vanished.txt");
    let open = OpenTarget::path(&file).unwrap();
    let reveal = OpenTarget::reveal(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    let session = bus.bus();
    let started = Instant::now();
    assert!(matches!(
        open.execute_on(&session, &Origin::default()),
        Err(OpenError::Io(_))
    ));
    assert!(matches!(
        reveal.execute_on(&session, &Origin::default()),
        Err(OpenError::Io(_))
    ));
    assert!(started.elapsed() < Duration::from_millis(10));
}

#[test]
fn a_target_the_desktop_accepts_but_cannot_open_is_reported_as_failed() {
    let Some(bus) = support::bus() else { return };
    let (portal, events) = desktop(
        &bus,
        Desktop {
            open_uri: Some(true),
            ..Desktop::default()
        },
    );
    let answer = |code: u32| {
        portal.emit(
            support::REQUEST_PATH,
            "org.freedesktop.portal.Request",
            "Response",
            &(
                code,
                std::collections::HashMap::<String, zbus::zvariant::OwnedValue>::new(),
            ),
        );
    };
    for (code, opened) in [(0, true), (1, true), (2, false)] {
        let (finished, result) = channel();
        OpenTarget::url("https://example.com/unhandled")
            .unwrap()
            .dispatch(&bus.bus(), &Origin::default(), move |outcome| {
                finished.send(outcome.is_ok()).unwrap();
            })
            .unwrap();
        assert!(matches!(next(&events), Event::OpenUri { .. }));
        assert!(result.try_recv().is_err(), "the desktop has not answered");
        answer(code);
        assert_eq!(result.recv_timeout(WAIT), Ok(opened), "response {code}");
    }
}
