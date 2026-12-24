use aqua_shell_win32::instance::{SecondLaunch, UrlScheme, UrlSchemeError, MAX_LAUNCH_UNITS};

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[test]
fn a_launch_survives_the_trip_with_empty_and_unpaired_surrogate_arguments() {
    let launch = SecondLaunch::from_units(
        units(r"C:\work"),
        [units("--open"), vec![], vec![0xD800, 0x41], units("ø.md")],
    );
    let wire = launch.encode().expect("encodes");
    assert_eq!(SecondLaunch::decode(&wire), Some(launch));
    let bare = SecondLaunch::from_units(units(r"C:\"), []);
    assert_eq!(
        SecondLaunch::decode(&bare.encode().expect("encodes")),
        Some(bare)
    );
}

#[test]
fn malformed_and_oversized_launches_are_refused() {
    assert_eq!(SecondLaunch::decode(&[]), None);
    assert_eq!(SecondLaunch::decode(&units("cut off")), None);
    let embedded = SecondLaunch::from_units(units("C:"), [vec![0x41, 0, 0x42]]);
    assert_eq!(embedded.encode(), None);
    let huge = SecondLaunch::from_units(units("C:"), [vec![0x41; MAX_LAUNCH_UNITS]]);
    assert_eq!(huge.encode(), None);
}

#[test]
fn only_arguments_of_the_registered_scheme_count_as_links() {
    let scheme = UrlScheme::new("Artisan").expect("scheme");
    let launch = SecondLaunch::from_units(
        units("C:"),
        [
            units("ARTISAN://thread/1"),
            units("https://example.com"),
            units(r"C:\artisan"),
            units("artisan"),
        ],
    );
    assert_eq!(launch.urls(&scheme), ["ARTISAN://thread/1"]);
}

#[test]
fn schemes_that_are_invalid_or_belong_to_the_system_are_refused() {
    let refused = |scheme: &str| UrlScheme::new(scheme).expect_err(scheme);
    assert!(matches!(refused("HTTPS"), UrlSchemeError::Reserved { .. }));
    assert!(matches!(refused("c"), UrlSchemeError::TooShort { .. }));
    assert!(matches!(
        refused(r"a\shell"),
        UrlSchemeError::InvalidCharacter {
            character: '\\',
            ..
        }
    ));
    assert!(matches!(
        refused("7zip"),
        UrlSchemeError::LeadingCharacter { .. }
    ));
}

#[cfg(windows)]
mod native {
    use super::*;
    use aqua_protocol::{Instant, WindowId};
    use aqua_shell::AppId;
    use aqua_shell_win32::instance::{
        claim, open_url, register_url_scheme, unregister_url_scheme, Claim, SchemeRegistrationError,
    };
    use aqua_shell_win32::{now, quit, run, Handler, ShellEvent, Window, WindowOptions};
    use std::path::Path;
    use std::process::{Child, Command};
    use std::time::Duration;

    const SECOND: &str = "AQUA_INSTANCE_TEST_APP";
    const LINK: &str = "aqua-instance-test://open?file=a%20b";

    struct Links {
        opened: std::sync::mpsc::Sender<String>,
        second: Child,
        deadline: Instant,
    }

    impl Handler for Links {
        fn window_event(&mut self, _: WindowId, event: ShellEvent) {
            if let ShellEvent::OpenUrl(url) = event {
                self.opened.send(url).expect("the test is listening");
            }
        }

        fn tick(&mut self, at: Instant) -> Option<Instant> {
            assert!(at < self.deadline, "the second process never finished");
            match self.second.try_wait().expect("second process") {
                Some(status) => {
                    assert!(status.success(), "second process: {status}");
                    quit();
                    None
                }
                None => Some(at + Duration::from_millis(10)),
            }
        }
    }

    #[test]
    fn second_process() {
        let Ok(app) = std::env::var(SECOND) else {
            return;
        };
        let app = AppId::new(app).expect("app id");
        let outcome = claim(&app, [LINK.into()], Box::new(|_| {})).expect("claim");
        assert!(matches!(outcome, Claim::Done));
    }

    #[test]
    fn a_second_process_hands_its_link_to_the_running_window_and_exits() {
        let app = AppId::new(format!(
            "com.artisanstreet.InstanceTest{}",
            std::process::id()
        ))
        .expect("app id");
        let scheme = UrlScheme::new("aqua-instance-test").expect("scheme");
        let window = Window::create(&WindowOptions {
            visible: false,
            ..Default::default()
        })
        .expect("window");
        let id = window.id();
        let first = claim(
            &app,
            [],
            Box::new(move |launch| {
                assert_eq!(
                    launch.working_directory(),
                    std::env::temp_dir()
                        .components()
                        .collect::<std::path::PathBuf>()
                );
                launch
                    .urls(&scheme)
                    .into_iter()
                    .for_each(|url| open_url(id, url));
            }),
        )
        .expect("claim");
        assert!(matches!(first, Claim::First(_)));
        let second = Command::new(std::env::current_exe().expect("test binary"))
            .args(["--exact", "native::second_process"])
            .env(SECOND, app.as_str())
            .current_dir(std::env::temp_dir())
            .spawn()
            .expect("second process");
        let (opened, links) = std::sync::mpsc::channel();
        run(Links {
            opened,
            second,
            deadline: now() + Duration::from_secs(20),
        })
        .expect("loop");
        window.destroy();
        assert_eq!(links.try_iter().collect::<Vec<_>>(), [LINK]);
        drop(first);
        assert!(matches!(
            claim(&app, [], Box::new(|_| {})),
            Ok(Claim::First(_))
        ));
    }

    #[test]
    fn forwarding_can_release_the_claim_without_dropping_the_running_callback() {
        use std::cell::{Cell, RefCell};
        use std::rc::Rc;

        let app = AppId::new(format!(
            "com.artisanstreet.ReleaseTest{}",
            std::process::id()
        ))
        .expect("app id");
        let owner = Rc::new(RefCell::new(None));
        let released = Rc::downgrade(&owner);
        let callback_state = Rc::new(());
        let observed = Rc::downgrade(&callback_state);
        let alive_after_release = Rc::new(Cell::new(false));
        let result = alive_after_release.clone();
        let first = claim(
            &app,
            [],
            Box::new(move |_| {
                let running = Rc::downgrade(&callback_state);
                let result = result.clone();
                released.upgrade().expect("owner").take();
                result.set(running.upgrade().is_some());
            }),
        )
        .expect("first claim");
        *owner.borrow_mut() = Some(first);
        assert!(matches!(claim(&app, [], Box::new(|_| {})), Ok(Claim::Done)));
        assert!(alive_after_release.get());
        assert!(observed.upgrade().is_none());
        assert!(matches!(
            claim(&app, [], Box::new(|_| {})),
            Ok(Claim::First(_))
        ));
    }

    #[test]
    fn a_registered_scheme_is_only_removed_by_the_program_it_opens() {
        let scheme =
            UrlScheme::new(format!("aqua-scheme-test-{}", std::process::id())).expect("scheme");
        let mine = Path::new(r"C:\Aqua Test\app.exe");
        register_url_scheme(&scheme, "Aqua scheme test", mine).expect("register");
        assert!(matches!(
            unregister_url_scheme(&scheme, Path::new(r"C:\other.exe")),
            Err(SchemeRegistrationError::OtherProgram { command, .. })
                if command == r#""C:\Aqua Test\app.exe" "%1""#
        ));
        unregister_url_scheme(&scheme, mine).expect("unregister");
        assert!(matches!(
            unregister_url_scheme(&scheme, mine),
            Err(SchemeRegistrationError::Registry { .. })
        ));
    }
}
