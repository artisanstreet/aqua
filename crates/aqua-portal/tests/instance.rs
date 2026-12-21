#![cfg(target_os = "linux")]

mod support;

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use aqua_portal::instance::{
    claim_on, Claim, ClaimError, DeliveryError, FirstInstance, SecondLaunch,
};
use aqua_portal::testing::PrivateBus;
use aqua_shell::AppId;
use zbus::zvariant::Value;

fn app() -> AppId {
    AppId::new("com.aqua-test.Editor").unwrap()
}

fn launch(arguments: Vec<OsString>, token: Option<&str>) -> SecondLaunch {
    SecondLaunch::new(
        PathBuf::from("/tmp/elsewhere"),
        arguments,
        token.map(str::to_owned),
    )
}

fn first(bus: &PrivateBus) -> (FirstInstance, Receiver<SecondLaunch>) {
    let (sender, received) = channel();
    let claimed = claim_on(
        &bus.bus(),
        &app(),
        launch(Vec::new(), None),
        Arc::new(move |launch| sender.send(launch).map_err(|_| DeliveryError::Closed)),
    )
    .unwrap();
    match claimed {
        Claim::First(first) => (first, received),
        Claim::Done => panic!("nobody else holds the name on a private bus"),
    }
}

fn ignore() -> aqua_portal::instance::OnLaunch {
    Arc::new(|launch| panic!("a second instance receives no launches: {launch:?}"))
}

#[test]
fn a_second_launch_hands_its_exact_arguments_to_the_first_and_is_done() {
    let Some(bus) = support::bus() else { return };
    let (running, received) = first(&bus);
    let sent = launch(
        vec![
            "myapp://open?id=1".into(),
            OsString::from_vec(vec![b'f', 0xff, b'o']),
        ],
        Some("token-9"),
    );
    let second = claim_on(&bus.bus(), &app(), sent.clone(), ignore()).unwrap();
    assert!(matches!(second, Claim::Done));
    assert_eq!(received.recv_timeout(support::WAIT), Ok(sent));

    drop(running);
    let third = claim_on(&bus.bus(), &app(), launch(Vec::new(), None), ignore()).unwrap();
    assert!(
        matches!(third, Claim::First(_)),
        "the name is free once the first instance ends"
    );
}

#[test]
fn a_link_the_desktop_opens_through_dbus_activation_arrives_as_a_launch() {
    let Some(bus) = support::bus() else { return };
    let (_running, received) = first(&bus);
    let desktop = zbus::block_on(
        zbus::connection::Builder::address(bus.address())
            .unwrap()
            .build(),
    )
    .unwrap();
    let platform = HashMap::from([("activation-token", Value::from("token-4"))]);
    zbus::block_on(desktop.call_method(
        Some("com.aqua-test.Editor"),
        "/com/aqua_test/Editor",
        Some("org.freedesktop.Application"),
        "Open",
        &(vec!["myapp://note/7"], platform),
    ))
    .unwrap();
    let opened = received.recv_timeout(support::WAIT).unwrap();
    assert_eq!(opened.arguments(), vec![OsString::from("myapp://note/7")]);
    assert_eq!(opened.activation_token(), Some("token-4"));

    zbus::block_on(desktop.call_method(
        Some("com.aqua-test.Editor"),
        "/com/aqua_test/Editor",
        Some("org.freedesktop.Application"),
        "Activate",
        &(HashMap::<&str, Value<'_>>::new(),),
    ))
    .unwrap();
    let activated = received.recv_timeout(support::WAIT).unwrap();
    assert!(activated.arguments().is_empty());
    assert_eq!(activated.activation_token(), None);
}

#[test]
fn claiming_twice_on_the_same_bus_preserves_the_original_listener() {
    let Some(bus) = support::bus() else { return };
    let session = bus.bus();
    let (sender, received) = channel();
    let claim = claim_on(
        &session,
        &app(),
        launch(Vec::new(), None),
        Arc::new(move |launch| sender.send(launch).map_err(|_| DeliveryError::Closed)),
    )
    .unwrap();
    assert!(matches!(claim, Claim::First(_)));
    for id in 1..=2 {
        let sent = launch(vec![format!("myapp://note/{id}").into()], None);
        let secondary = claim_on(&session, &app(), sent.clone(), ignore()).unwrap();
        assert!(matches!(secondary, Claim::Done));
        assert_eq!(received.recv_timeout(support::WAIT), Ok(sent));
    }
    drop(received);
    assert!(matches!(
        claim_on(&session, &app(), launch(Vec::new(), None), ignore()),
        Err(ClaimError::Rejected { .. })
    ));
}

#[test]
fn malformed_launches_do_not_reach_the_app_or_block_a_later_link() {
    let Some(bus) = support::bus() else { return };
    let (_running, received) = first(&bus);
    let desktop = zbus::block_on(
        zbus::connection::Builder::address(bus.address())
            .unwrap()
            .build(),
    )
    .unwrap();
    let invalid = HashMap::from([("activation-token", Value::from(8_u32))]);
    let result = zbus::block_on(desktop.call_method(
        Some("com.aqua-test.Editor"),
        "/com/aqua_test/Editor",
        Some("org.freedesktop.Application"),
        "Open",
        &(vec!["myapp://note/23"], invalid),
    ));
    assert!(
        matches!(result, Err(zbus::Error::MethodError(name, ..)) if name == "org.freedesktop.DBus.Error.InvalidArgs")
    );
    for invalid in [
        SecondLaunch::new(PathBuf::from("relative"), [], None),
        launch(vec!["contains\0null".into()], None),
        launch(vec!["a".repeat(2 * 1024 * 1024).into()], None),
    ] {
        assert!(matches!(
            claim_on(&bus.bus(), &app(), invalid, ignore()),
            Err(ClaimError::Rejected { .. })
        ));
    }
    let valid = launch(vec!["myapp://note/33".into()], None);
    assert!(matches!(
        claim_on(&bus.bus(), &app(), valid.clone(), ignore()),
        Ok(Claim::Done)
    ));
    assert_eq!(received.recv_timeout(support::WAIT), Ok(valid));
}

#[test]
fn a_name_held_by_another_program_is_an_error_and_not_a_lost_launch() {
    let Some(bus) = support::bus() else { return };
    let stranger = zbus::block_on(
        zbus::connection::Builder::address(bus.address())
            .unwrap()
            .name("com.aqua-test.Editor")
            .unwrap()
            .build(),
    )
    .unwrap();
    let _answering = stranger.object_server();
    assert!(matches!(
        claim_on(&bus.bus(), &app(), launch(Vec::new(), None), ignore()),
        Err(ClaimError::Rejected { .. })
    ));
}
