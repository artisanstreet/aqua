#![cfg(target_os = "linux")]

mod support;

use aqua_shell_wayland::testing::{capture, Compositor, Options, VirtualPointer};
use aqua_shell_wayland::{ShellEvent, Window};
use std::rc::Rc;
use std::time::Duration;
use support::{
    drive, events, floating, forwarded_presses, gesture, options, ready, Act, Context, Flow,
};

const WIDTH: i32 = 400;
const HEIGHT: i32 = 300;
const BAR: i32 = 38;
const LIGHT: [u8; 4] = [235, 235, 235, 255];
const DARK: [u8; 4] = [48, 48, 48, 255];
const CONTENT: [u8; 4] = [0x80, 0x80, 0x80, 255];
const CLOSE: (i32, i32) = (WIDTH - 24, BAR / 2);

fn undecorated() -> Option<Rc<Compositor>> {
    support::compositor_with(Options {
        hidden_globals: vec!["zxdg_decoration_manager_v1".into()],
        ..Options::default()
    })
}

fn native(compositor: &Compositor, app: &str) -> Window {
    floating(compositor, app);
    Window::create(&options(app, (f64::from(WIDTH), f64::from(HEIGHT)))).unwrap()
}

fn pixel(compositor: &Compositor, x: i32, y: i32) -> [u8; 4] {
    let [b, g, r, _] = capture(compositor, false)
        .unwrap()
        .bgra_at(x as u32, y as u32)
        .unwrap();
    [r, g, b, 255]
}

fn entered(context: &Context<'_>) -> bool {
    context.saw(|event| *event == ShellEvent::PointerEntered)
}

#[test]
fn a_compositor_without_server_decorations_gets_a_themed_title_bar_above_the_content() {
    let Some(compositor) = undecorated() else {
        return;
    };
    let app = "com.aqua.test.drawn";
    let window = native(&compositor, app);
    assert!(!window.has_server_decorations());
    let checker = compositor.clone();
    let mut painted = 0;
    drive(&[window], Duration::from_secs(10), move |context| {
        let Some(rect) = ready(&checker, app).filter(|_| context.focused()) else {
            return Flow::Wait(Duration::from_millis(20));
        };
        assert_eq!((rect.width, rect.height), (WIDTH, HEIGHT + BAR));
        let bar = pixel(&checker, rect.x + 40, rect.y + BAR / 2);
        let below = pixel(&checker, rect.x + 40, rect.y + BAR + 20);
        match (painted, bar, below) {
            (0, LIGHT, CONTENT) => {
                assert!(window.set_dark(true));
                painted = 1;
            }
            (1, DARK, CONTENT) => return Flow::Done,
            _ => {}
        }
        Flow::Wait(Duration::from_millis(20))
    });
    assert_eq!(window.logical_size(), (WIDTH as u32, HEIGHT as u32));
}

#[test]
fn dragging_the_drawn_title_bar_moves_the_window_and_the_content_keeps_its_clicks() {
    let Some(compositor) = undecorated() else {
        return;
    };
    let app = "com.aqua.test.drawnmove";
    let window = native(&compositor, app);
    let pointer = VirtualPointer::new(&compositor).unwrap();
    let (log, before) = gesture(
        compositor.clone(),
        pointer,
        window,
        app,
        vec![
            Act::Move(100, 200),
            Act::Move(100, 20),
            Act::Press,
            Act::Move(140, 50),
            Act::Move(180, 80),
            Act::Release,
            Act::Move(180, 260),
            Act::Press,
            Act::Release,
        ],
        |_, _, context| {
            context.saw(|event| {
                matches!(
                    event,
                    ShellEvent::Input(aqua_core::InputEvent::PointerUp(..))
                )
            })
        },
    );
    let after = compositor.view_rect(app).unwrap();
    assert_eq!((after.x - before.x, after.y - before.y), (80, 60));
    assert_eq!(forwarded_presses(&log), 2, "only the content click");
}

#[test]
fn the_drawn_close_button_asks_the_app_to_close() {
    let Some(compositor) = undecorated() else {
        return;
    };
    let app = "com.aqua.test.drawnclose";
    let window = native(&compositor, app);
    let pointer = VirtualPointer::new(&compositor).unwrap();
    let (log, _) = gesture(
        compositor.clone(),
        pointer,
        window,
        app,
        vec![
            Act::Move(100, 200),
            Act::Move(CLOSE.0, CLOSE.1),
            Act::Press,
            Act::Move(100, 20),
            Act::Release,
            Act::Move(CLOSE.0, CLOSE.1),
            Act::Press,
            Act::Release,
        ],
        |_, _, context| context.saw(|event| *event == ShellEvent::CloseRequested),
    );
    let seen = events(&log);
    assert_eq!(
        seen.iter()
            .filter(|event| **event == ShellEvent::CloseRequested)
            .count(),
        1,
        "a press dragged off the button does not close"
    );
    assert!(
        !seen
            .iter()
            .any(|event| matches!(event, ShellEvent::CaptionHover(_))),
        "the app draws none of these buttons, so it hears no caption hover"
    );
}

#[test]
fn dragging_the_top_edge_of_the_drawn_title_bar_resizes_the_window() {
    let Some(compositor) = undecorated() else {
        return;
    };
    let app = "com.aqua.test.drawnedge";
    let window = native(&compositor, app);
    let pointer = VirtualPointer::new(&compositor).unwrap();
    let (_, before) = gesture(
        compositor.clone(),
        pointer,
        window,
        app,
        vec![
            Act::Move(100, 200),
            Act::Move(100, 2),
            Act::Press,
            Act::Move(100, -20),
            Act::Move(100, -38),
            Act::Release,
        ],
        |compositor, start, context| {
            entered(context)
                && compositor
                    .view_rect(app)
                    .is_some_and(|rect| rect.height == start.height + 40)
        },
    );
    assert_eq!(window.inner_size().1 as i32, before.height - BAR + 40);
}

#[test]
fn fullscreen_hides_the_drawn_title_bar_and_gives_its_room_to_the_content() {
    let Some(compositor) = undecorated() else {
        return;
    };
    let app = "com.aqua.test.drawnfull";
    let window = native(&compositor, app);
    let checker = compositor.clone();
    let mut asked = false;
    let log = drive(&[window], Duration::from_secs(10), move |context| {
        if !context.focused() || ready(&checker, app).is_none() {
            return Flow::Wait(Duration::from_millis(20));
        }
        if !asked {
            window.set_fullscreen(true).unwrap();
            asked = true;
        }
        match window.is_fullscreen() && pixel(&checker, 300, 10) == CONTENT {
            true => Flow::Done,
            false => Flow::Wait(Duration::from_millis(20)),
        }
    });
    assert_eq!(window.inner_size(), (1280, 800));
    assert!(events(&log).contains(&ShellEvent::Fullscreen(true)));
}
