#![cfg(target_os = "linux")]

mod support;

use aqua_shell_wayland::testing::{capture, Compositor, Options};
use aqua_shell_wayland::{ShellEvent, Unsupported, Window, WindowOptions};
use std::time::Duration;
use support::{drive, floating, options, ready, Flow};

const CONTENT: [u8; 4] = [0x80, 0x80, 0x80, 0xff];
const POPUP: [u8; 4] = [0x20, 0xc0, 0x40, 0xff];

fn popup(owner: Window, position: (i32, i32)) -> Window {
    Window::create(&WindowOptions {
        owner: Some(owner.id()),
        position: Some(position),
        ..WindowOptions::panel((120.0, 80.0))
    })
    .unwrap()
}

fn paint_popup(window: Window) {
    let (width, height) = window.inner_size();
    window.present_bgra(
        width,
        height,
        &POPUP.repeat(width as usize * height as usize),
    );
}

fn at(compositor: &Compositor, x: i32, y: i32) -> [u8; 4] {
    let [b, g, r, _] = capture(compositor, false)
        .unwrap()
        .bgra_at(x as u32, y as u32)
        .unwrap();
    [b, g, r, 0xff]
}

#[test]
fn an_owned_panel_with_a_position_opens_as_a_popup_beside_its_owner_and_moves() {
    let Some(compositor) = support::compositor_with(Options {
        hidden_globals: vec!["zxdg_decoration_manager_v1".into()],
        ..Options::default()
    }) else {
        return;
    };
    let app = "com.aqua.test.popup";
    floating(&compositor, app);
    let owner = Window::create(&options(app, (400.0, 300.0))).unwrap();
    let bar = 38;
    let probe = compositor.clone();
    let mut open: Option<Window> = None;
    let mut moved = false;
    let log = drive(&[owner], Duration::from_secs(10), move |_| {
        let Some(rect) = ready(&probe, app) else {
            return Flow::Wait(Duration::from_millis(20));
        };
        let window = *open.get_or_insert_with(|| popup(owner, (350, 100)));
        if window.is_visible() {
            paint_popup(window);
        }
        let inside = at(&probe, rect.x + 355, rect.y + bar + 105);
        let beyond = at(&probe, rect.x + 465, rect.y + bar + 175);
        let shifted = at(&probe, rect.x + 25, rect.y + bar + 25);
        match (moved, inside, beyond, shifted) {
            (false, POPUP, POPUP, CONTENT) => {
                window.set_position(20, 20).unwrap();
                moved = true;
            }
            (true, CONTENT, _, POPUP) => {
                owner.hide();
                assert!(!window.is_visible(), "a popup goes with its owner");
                return Flow::Done;
            }
            _ => {}
        }
        Flow::Wait(Duration::from_millis(20))
    });
    assert!(log.iter().any(|(id, event, _)| *id != owner.id()
        && *event
            == ShellEvent::Resized {
                width: 120,
                height: 80
            }));
    assert_eq!(
        owner.set_position(1, 1),
        Err(Unsupported::Position),
        "only popups have a place the client may choose"
    );
}
