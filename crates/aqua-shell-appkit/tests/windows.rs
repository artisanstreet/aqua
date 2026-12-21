#[cfg(target_os = "macos")]
mod support;

fn main() {
    #[cfg(target_os = "macos")]
    support::main(&cases::ALL);
    #[cfg(not(target_os = "macos"))]
    println!("windows: skipped; requires macOS");
}

#[cfg(target_os = "macos")]
mod cases {
    use super::support::{self, case, events_of, script, stage, Case};
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers};
    use aqua_protocol::{Instant, WindowId};
    use aqua_shell_appkit::testing::inject::{self, Keystroke};
    use aqua_shell_appkit::testing::{self, desktop, Caption};
    use aqua_shell_appkit::{now, run, schedule, Handler, ShellEvent, Window};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    pub const ALL: [Case; 9] = [
        case(
            "a_new_window_reports_its_backing_scale_before_its_physical_size",
            scale_first,
        ),
        case("resizing_emits_physical_sizes", resizing),
        case(
            "minimizing_and_restoring_emit_minimized_both_ways",
            minimizing,
        ),
        case(
            "ordering_a_window_out_marks_it_covered_and_showing_it_uncovers_it",
            covering,
        ),
        case(
            "closing_through_the_red_button_asks_before_destroying",
            red_button,
        ),
        case("command_q_asks_every_window_to_close", command_q),
        case(
            "termination_waits_for_the_windows_to_close_and_then_proceeds",
            termination_proceeds,
        ),
        case(
            "a_window_that_stays_open_cancels_termination",
            termination_vetoed,
        ),
        case(
            "links_opened_before_and_after_the_first_window_all_arrive_in_order",
            links,
        ),
        case(
            "asking_for_full_screen_reports_fullscreen_rather_than_maximized",
            fullscreen,
        ),
        case(
            "an_always_on_top_window_stays_above_a_window_brought_forward",
            always_on_top,
        ),
        case(
            "a_window_that_cannot_close_ignores_its_close_button",
            not_closable,
        ),
    ];

    const LIMIT: Duration = Duration::from_secs(20);

    fn resized(event: &ShellEvent) -> bool {
        matches!(event, ShellEvent::Resized { .. })
    }

    fn scale_first() {
        if !support::appkit() {
            return;
        }
        let window = Window::create(&support::options("scale", (320.0, 240.0))).expect("window");
        let scale = window.scale();
        let log = script(
            LIMIT,
            vec![stage(
                "settle",
                || {},
                |cx| cx.saw(|event| *event == ShellEvent::Covered(false)),
            )],
        );
        let events = events_of(&log, window.id());
        let scale_at = events
            .iter()
            .position(|event| matches!(event, ShellEvent::ScaleChanged { .. }))
            .expect("the window reports its scale");
        let size_at = events
            .iter()
            .position(resized)
            .expect("the window reports its size");
        assert!(scale_at < size_at, "{events:?}");
        assert_eq!(events[scale_at], ShellEvent::ScaleChanged { scale });
        assert_eq!(
            events[size_at],
            ShellEvent::Resized {
                width: (320.0 * scale).round() as u32,
                height: (240.0 * scale).round() as u32,
            }
        );
        assert_eq!(
            window.inner_size(),
            ((320.0 * scale) as u32, (240.0 * scale) as u32)
        );
    }

    fn resizing() {
        if !support::appkit() {
            return;
        }
        let window = Window::create(&support::options("resize", (320.0, 240.0))).expect("window");
        let scale = window.scale();
        let wanted = ShellEvent::Resized {
            width: (400.0 * scale).round() as u32,
            height: (300.0 * scale).round() as u32,
        };
        let expected = wanted.clone();
        script(
            LIMIT,
            vec![stage(
                "resize",
                move || {
                    window
                        .set_logical_size(400.0, 300.0)
                        .expect("a normal window resizes")
                },
                move |cx| cx.saw(|event| *event == expected),
            )],
        );
        assert_eq!(window.logical_size(), (400, 300));
        let lease = window
            .layer_lease()
            .expect("a live window leases its layer");
        assert_eq!(
            lease.geometry().physical,
            (
                (400.0 * scale).round() as u32,
                (300.0 * scale).round() as u32
            )
        );
    }

    fn minimizing() {
        if !support::appkit() {
            return;
        }
        let window = Window::create(&support::options("minimize", (320.0, 240.0))).expect("window");
        let log = script(
            LIMIT,
            vec![
                stage(
                    "shown",
                    || {},
                    |cx| cx.saw(|event| *event == ShellEvent::Covered(false)),
                ),
                stage(
                    "minimize",
                    move || window.minimize().expect("a minimizable window minimizes"),
                    |cx| cx.saw(|event| *event == ShellEvent::Minimized(true)),
                ),
                stage(
                    "restore",
                    move || window.restore_minimized(),
                    |cx| cx.saw(|event| *event == ShellEvent::Minimized(false)),
                ),
            ],
        );
        let events = events_of(&log, window.id());
        let down = events
            .iter()
            .position(|event| *event == ShellEvent::Minimized(true))
            .expect("minimized");
        assert!(
            events[down..].contains(&ShellEvent::Covered(true)),
            "a minimized window is covered: {events:?}"
        );
    }

    fn covering() {
        if !support::appkit() {
            return;
        }
        let window = Window::create(&support::options("cover", (320.0, 240.0))).expect("window");
        script(
            LIMIT,
            vec![
                stage(
                    "shown",
                    || {},
                    |cx| cx.saw(|event| *event == ShellEvent::Covered(false)),
                ),
                stage(
                    "hide",
                    move || window.hide(),
                    |cx| cx.saw(|event| *event == ShellEvent::Covered(true)),
                ),
                stage(
                    "show",
                    move || window.show().expect("show"),
                    move |cx| {
                        cx.saw(|event| *event == ShellEvent::Covered(false))
                            && aqua_shell_appkit::testing::exposed(window)
                            && !window.is_covered()
                    },
                ),
            ],
        );
        let lease = window.layer_lease().expect("lease");
        assert_eq!(
            lease.geometry().covered,
            window.is_covered(),
            "the layer lease follows occlusion"
        );
    }

    fn red_button() {
        if !support::appkit() {
            return;
        }
        let window = Window::create(&support::options("close", (320.0, 240.0))).expect("window");
        let _keeps_the_loop_alive = Window::create(&aqua_shell_appkit::WindowOptions {
            visible: false,
            ..support::options("other", (100.0, 100.0))
        })
        .expect("window");
        let log = script(
            LIMIT,
            vec![
                stage(
                    "shown",
                    || {},
                    |cx| cx.saw(|event| *event == ShellEvent::Covered(false)),
                ),
                stage(
                    "click close",
                    move || testing::click_caption_button(window, Caption::Close),
                    |cx| cx.saw(|event| *event == ShellEvent::CloseRequested),
                ),
                stage(
                    "still open",
                    move || assert!(window.is_visible(), "the red button only asks"),
                    |_| true,
                ),
                stage(
                    "destroy",
                    move || window.destroy(),
                    |cx| cx.saw(|event| *event == ShellEvent::Destroyed),
                ),
            ],
        );
        let events = events_of(&log, window.id());
        let asked = events
            .iter()
            .position(|event| *event == ShellEvent::CloseRequested)
            .expect("asked");
        let gone = events
            .iter()
            .position(|event| *event == ShellEvent::Destroyed)
            .expect("destroyed");
        assert!(asked < gone, "{events:?}");
        assert_eq!(window.title(), "", "a destroyed window has no state left");
    }

    fn command_q() {
        if !support::appkit() {
            return;
        }
        let first = Window::create(&support::options("first", (320.0, 240.0))).expect("window");
        let second = Window::create(&support::options("second", (320.0, 240.0))).expect("window");
        let stroke = Keystroke {
            code: 12,
            characters: "q",
            ignoring_modifiers: "q",
            modifiers: Modifiers::LOGO,
            repeat: false,
        };
        let log = script(
            LIMIT,
            vec![
                stage("activate", testing::activate, |cx| cx.focused()),
                stage(
                    "command q",
                    move || inject::key_down(second, stroke),
                    move |cx| {
                        cx.saw_on(first.id(), |event| *event == ShellEvent::CloseRequested)
                            && cx.saw_on(second.id(), |event| *event == ShellEvent::CloseRequested)
                    },
                ),
            ],
        );
        let typed_q = support::inputs(&log).into_iter().any(|input| {
            matches!(
                input,
                InputEvent::KeyDown(KeyEvent {
                    key: Key::Char('q'),
                    ..
                })
            )
        });
        assert!(
            !typed_q,
            "the menu owns Command-Q, so the app never sees the key"
        );
    }

    struct ClosesOnRequest {
        windows: Vec<Window>,
        asked: bool,
    }

    impl Handler for ClosesOnRequest {
        fn window_event(&mut self, id: WindowId, event: ShellEvent) {
            if event == ShellEvent::CloseRequested {
                self.windows
                    .iter()
                    .filter(|window| window.id() == id)
                    .for_each(|window| window.destroy());
            }
        }

        fn tick(&mut self, _now: Instant) -> Option<Instant> {
            if !std::mem::replace(&mut self.asked, true) {
                drop(desktop::request_termination());
            }
            None
        }
    }

    fn termination_proceeds() {
        if !support::appkit() {
            return;
        }
        let windows = ["first", "second"]
            .map(|title| Window::create(&support::options(title, (320.0, 240.0))).expect("window"))
            .to_vec();
        schedule(now());
        run(ClosesOnRequest {
            windows,
            asked: false,
        })
        .expect("the loop runs");
        panic!("the loop returned, so AppKit was told to cancel instead of to terminate");
    }

    fn termination_vetoed() {
        if !support::appkit() {
            return;
        }
        let window = Window::create(&support::options("stays", (320.0, 240.0))).expect("window");
        let answered = Rc::new(RefCell::new(None));
        let request = answered.clone();
        let log = script(
            LIMIT,
            vec![stage(
                "terminate",
                move || *request.borrow_mut() = Some(desktop::request_termination()),
                move |cx| {
                    cx.saw(|event| *event == ShellEvent::CloseRequested)
                        && answered
                            .borrow()
                            .as_ref()
                            .is_some_and(|answered| answered.load(Ordering::Acquire))
                },
            )],
        );
        assert!(
            events_of(&log, window.id()).contains(&ShellEvent::CloseRequested),
            "the window was asked to close"
        );
        assert!(window.is_visible(), "the window stayed open");
    }

    fn links() {
        if !support::appkit() {
            return;
        }
        desktop::open_links(&["aqua-test://launch"]);
        let window = Window::create(&support::options("links", (320.0, 240.0))).expect("window");
        let log = script(
            LIMIT,
            vec![stage(
                "open",
                || desktop::open_links(&["aqua-test://thread/7?tab=a%20b", "aqua-test://last"]),
                |cx| cx.saw(|event| *event == ShellEvent::OpenUrl("aqua-test://last".into())),
            )],
        );
        let opened: Vec<_> = events_of(&log, window.id())
            .into_iter()
            .filter_map(|event| match event {
                ShellEvent::OpenUrl(link) => Some(link),
                _ => None,
            })
            .collect();
        assert_eq!(
            opened,
            [
                "aqua-test://launch",
                "aqua-test://thread/7?tab=a%20b",
                "aqua-test://last"
            ]
        );
    }

    fn fullscreen() {
        if !support::appkit() {
            return;
        }
        let hidden = Window::create(&aqua_shell_appkit::WindowOptions {
            visible: false,
            ..support::options("hidden", (200.0, 200.0))
        })
        .expect("window");
        assert_eq!(
            hidden.set_fullscreen(true),
            Err(aqua_shell_appkit::Unsupported::HiddenFullscreen)
        );
        let window = Window::create(&support::options("full", (320.0, 240.0))).expect("window");
        let log = script(
            LIMIT,
            vec![
                stage("activate", testing::activate, |cx| cx.focused()),
                stage(
                    "enter",
                    move || {
                        window
                            .set_fullscreen(true)
                            .expect("a shown window goes full screen")
                    },
                    |cx| cx.saw(|event| *event == ShellEvent::Fullscreen(true)),
                ),
                stage(
                    "leave",
                    move || window.set_fullscreen(false).expect("it leaves full screen"),
                    |cx| cx.saw(|event| *event == ShellEvent::Fullscreen(false)),
                ),
            ],
        );
        assert!(
            !events_of(&log, window.id()).contains(&ShellEvent::Maximized(true)),
            "full screen is not reported as maximized"
        );
    }

    fn always_on_top() {
        if !support::appkit() {
            return;
        }
        let pinned = Window::create(&support::options("pinned", (320.0, 240.0))).expect("window");
        let other = Window::create(&support::options("other", (420.0, 300.0))).expect("window");
        let numbers = [pinned, other].map(|window| testing::window_number(window).expect("number"));
        let order = move || {
            testing::screen::front_to_back(std::process::id())
                .into_iter()
                .filter(|number| numbers.contains(number))
                .collect::<Vec<_>>()
        };
        script(
            LIMIT,
            vec![
                stage("activate", testing::activate, |cx| cx.focused()),
                stage(
                    "pin and raise the other",
                    move || {
                        pinned.set_topmost(true);
                        let _ = other.activate();
                    },
                    move |_| order() == numbers,
                ),
            ],
        );
        assert!(pinned.is_topmost());
    }

    fn not_closable() {
        if !support::appkit() {
            return;
        }
        let window = Window::create(&support::options("stuck", (320.0, 240.0))).expect("window");
        window.set_closable(false);
        let log = script(
            LIMIT,
            vec![
                stage(
                    "shown",
                    || {},
                    |cx| cx.saw(|event| *event == ShellEvent::Covered(false)),
                ),
                stage(
                    "click close",
                    move || testing::click_caption_button(window, Caption::Close),
                    |_| true,
                ),
                stage("restore", move || window.set_closable(true), |_| true),
                stage(
                    "click close again",
                    move || testing::click_caption_button(window, Caption::Close),
                    |cx| cx.saw(|event| *event == ShellEvent::CloseRequested),
                ),
            ],
        );
        let asked = events_of(&log, window.id())
            .iter()
            .filter(|event| **event == ShellEvent::CloseRequested)
            .count();
        assert_eq!(asked, 1, "only the closable window asked to close");
    }
}
