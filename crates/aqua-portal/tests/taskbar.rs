#![cfg(target_os = "linux")]

mod support;

use std::collections::HashMap;

use aqua_core::Oklch;
use aqua_portal::taskbar::{BadgeError, Launcher, TaskbarBadge};
use aqua_shell::AppId;
use futures_lite::StreamExt;
use zbus::zvariant::OwnedValue;

fn badge(count: u32) -> TaskbarBadge {
    TaskbarBadge {
        count,
        color: Oklch {
            l: 0.6,
            c: 0.2,
            h: 30.0,
            alpha: 1.0,
        },
    }
}

#[test]
fn a_badge_count_emits_a_launcher_entry_update_for_the_app_id() {
    let Some(bus) = support::bus() else { return };
    let dock = zbus::block_on(
        zbus::connection::Builder::address(bus.address())
            .unwrap()
            .build(),
    )
    .unwrap();
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("com.canonical.Unity.LauncherEntry")
        .unwrap()
        .member("Update")
        .unwrap()
        .build();
    let mut updates =
        zbus::block_on(zbus::MessageStream::for_match_rule(rule, &dock, None)).unwrap();
    let mut next = || {
        let message = zbus::block_on(futures_lite::future::or(
            async { updates.next().await.map(|message| message.unwrap()) },
            async {
                async_io::Timer::after(support::WAIT).await;
                None
            },
        ))
        .expect("the dock receives an Update signal");
        let (uri, properties) = message
            .body()
            .deserialize::<(String, HashMap<String, OwnedValue>)>()
            .unwrap();
        let count = i64::try_from(&properties["count"]).unwrap();
        let visible = bool::try_from(&properties["count-visible"]).unwrap();
        (uri, count, visible)
    };

    let launcher = Launcher::on(
        bus.bus(),
        Some(AppId::new("com.artisanstreet.Editor").unwrap()),
    );
    launcher.set_badge(Some(badge(12))).unwrap();
    assert_eq!(
        next(),
        (
            "application://com.artisanstreet.Editor.desktop".into(),
            12,
            true
        )
    );
    launcher.set_badge(None).unwrap();
    let (_, count, visible) = next();
    assert_eq!((count, visible), (0, false));
}

#[test]
fn badges_without_an_app_id_report_unsupported() {
    let Some(bus) = support::bus() else { return };
    let launcher = Launcher::on(bus.bus(), None);
    assert_eq!(
        launcher.set_badge(Some(badge(3))),
        Err(BadgeError::Unsupported)
    );
}

#[test]
fn rapid_badge_updates_return_immediately_and_coalesce_to_the_latest_state() {
    let Some(bus) = support::bus() else { return };
    let dock = zbus::block_on(
        zbus::connection::Builder::address(bus.address())
            .unwrap()
            .build(),
    )
    .unwrap();
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("com.canonical.Unity.LauncherEntry")
        .unwrap()
        .member("Update")
        .unwrap()
        .build();
    let mut updates =
        zbus::block_on(zbus::MessageStream::for_match_rule(rule, &dock, None)).unwrap();

    let launcher = Launcher::on(
        bus.bus(),
        Some(AppId::new("com.artisanstreet.Coalesce").unwrap()),
    );
    let started = std::time::Instant::now();
    for count in 1..=20 {
        launcher.set_badge(Some(badge(count))).unwrap();
    }
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_millis(10),
        "set_badge blocked the UI thread for {elapsed:?}"
    );

    let mut received = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(400);
    while std::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        let next = zbus::block_on(futures_lite::future::or(
            async { updates.next().await.map(|message| message.unwrap()) },
            async {
                async_io::Timer::after(remaining).await;
                None
            },
        ));
        let Some(message) = next else { break };
        let (_, properties) = message
            .body()
            .deserialize::<(String, HashMap<String, OwnedValue>)>()
            .unwrap();
        let count = i64::try_from(&properties["count"]).unwrap();
        received.push(count);
        if count == 20 {
            break;
        }
    }
    assert_eq!(received.last(), Some(&20));
    assert!(
        received.len() < 20,
        "expected rapid updates to coalesce, got all {} emissions: {received:?}",
        received.len()
    );
}

#[test]
fn badge_update_on_unreachable_bus_does_not_block_the_caller_thread() {
    let bus = aqua_portal::Bus::connect("unix:path=/nonexistent/aqua-hung-bus").unwrap();
    let launcher = Launcher::on(bus, Some(AppId::new("com.artisanstreet.Offline").unwrap()));
    let started = std::time::Instant::now();
    launcher.set_badge(Some(badge(5))).unwrap();
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_millis(10),
        "set_badge blocked on an unreachable bus for {elapsed:?}"
    );
}

#[test]
fn a_badge_the_bus_never_carries_reports_its_failure() {
    let bus = aqua_portal::Bus::connect("unix:path=/nonexistent/aqua-bus").unwrap();
    let (failed, failure) = std::sync::mpsc::channel();
    let launcher = Launcher::on(bus, Some(AppId::new("com.artisanstreet.Editor").unwrap()))
        .on_failure(move |error| failed.send(error).unwrap());
    launcher.set_badge(Some(badge(3))).unwrap();
    assert!(matches!(
        failure.recv_timeout(support::WAIT),
        Ok(BadgeError::Native(_))
    ));
}
