mod app {
    use std::io::Write;
    use std::rc::Rc;

    use aqua::style::{Oklch, Style};
    use aqua::ui::{Button, Container, PopupOptions, Text};
    use aqua::{pct, px, Context, Element, IntoView};
    use aqua_ui::overlay::{Align, Placement};

    pub const CHILD: &str = "AQUA_HOST_POPUPS_APP";
    pub const TITLE: &str = "aqua host popups";
    pub const APP_ID: &str = "org.aqua.HostPopups";
    pub const SIZE: (f32, f32) = (420.0, 260.0);
    pub const BUTTON: (f32, f32) = (300.0, 216.0);
    pub const ITEM: (f32, f32) = (300.0, 354.0);

    fn report(line: &str) {
        let mut out = std::io::stdout().lock();
        writeln!(out, "{line}").expect("the test driver reads app events");
        out.flush().expect("app events are flushed");
    }

    fn color(hex: &str) -> Oklch {
        Oklch::from_hex(hex).expect("the test colours are valid")
    }

    fn item(label: &'static str) -> Element {
        Button::builder()
            .styles([Style::new()
                .width(px(188.0))
                .height(px(32.0))
                .radius(px(6.0))
                .background(color("#2b2d33"))
                .text_color(color("#e8e9ed"))])
            .on_activate(move || report(&format!("chose {label}")))
            .child(Text::new(label).build())
            .build()
    }

    fn menu() -> Element {
        [
            "Open",
            "Open in New Window",
            "Rename",
            "Duplicate",
            "Copy Link",
            "Move to Trash",
        ]
        .into_iter()
        .fold(
            Container::new().styles([Style::new()
                .column()
                .width(px(200.0))
                .height(px(204.0))
                .padding(px(6.0))
                .radius(px(10.0))
                .background(color("#2b2d33"))
                .border_of(1.0, color("#4a4d57"))
                .shadow_of(0.0, 6.0, 12.0, Oklch::BLACK.with_alpha(0.5))]),
            |menu, label| menu.child(item(label)),
        )
        .build()
    }

    pub fn view(_: &Context) -> impl IntoView + use<> {
        let mut options = PopupOptions::menu();
        options.placement = Placement {
            align: Align::Start,
            ..Placement::below()
        };
        options.on_close = Some(Rc::new(|reason| report(&format!("closed {reason:?}"))));
        Container::new()
            .styles([Style::new()
                .column()
                .width(pct(100.0))
                .height(pct(100.0))
                .background(color("#17181c"))])
            .child(
                Button::builder()
                    .styles([Style::new()
                        .absolute_at(Some(270.0), Some(200.0), None, None)
                        .width(px(120.0))
                        .height(px(32.0))
                        .radius(px(6.0))
                        .background(color("#3a5bd9"))])
                    .child(Text::new("Actions").build())
                    .build()
                    .on_hover_change(|hovered| report(&format!("hover {hovered}")))
                    .popup(options, menu),
            )
            .build()
    }

    pub fn run() {
        let config = aqua::Config::default()
            .app_id(aqua::AppId::new(APP_ID).expect("the test app id is valid"))
            .window(
                aqua::Window::new()
                    .title(TITLE)
                    .size(px(SIZE.0), px(SIZE.1)),
            );
        if let Err(error) = aqua::App::new().config(config).run_with_context(view) {
            eprintln!("host_popups: the app failed: {error}");
            std::process::exit(1);
        }
    }
}

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(15);

struct App {
    child: Child,
    lines: Receiver<String>,
}

impl Drop for App {
    fn drop(&mut self) {
        if self
            .child
            .try_wait()
            .expect("the popup app has a process handle")
            .is_none()
        {
            self.child.kill().expect("the popup app can be stopped");
            self.child.wait().expect("the popup app can be reaped");
        }
    }
}

fn wait_for<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> Result<T, String> {
    let deadline = Instant::now() + LIMIT;
    while Instant::now() < deadline {
        if let Some(value) = probe() {
            return Ok(value);
        }
        std::thread::yield_now();
    }
    Err(format!("timed out waiting for {what}"))
}

fn start(prepare: impl FnOnce(&mut Command)) -> Result<App, String> {
    let program = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut command = Command::new(program);
    prepare(&mut command);
    let mut child = command
        .env(app::CHILD, "1")
        .env("AQUA_RENDER_WHEN_COVERED", "1")
        .env("AQUA_SMOKE_MS", "60000")
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    let output = child.stdout.take().expect("the child's stdout is piped");
    let (sender, lines) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            if sender
                .send(line.expect("the app reports UTF-8 events"))
                .is_err()
            {
                break;
            }
        }
    });
    Ok(App { child, lines })
}

fn line(app: &App, wanted: &str) -> Result<(), String> {
    let deadline = Instant::now() + LIMIT;
    let mut received = Vec::new();
    while Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let line = app
            .lines
            .recv_timeout(remaining)
            .map_err(|error| format!("waiting for {wanted}: {error}; received {received:?}"))?;
        if line == wanted {
            return Ok(());
        }
        received.push(line);
    }
    Err(format!(
        "the app never printed {wanted}; received {received:?}"
    ))
}

#[cfg(windows)]
mod native {
    use super::{app, line, start, wait_for};
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClientRect, GetForegroundWindow, GetWindow, GetWindowRect,
        GetWindowThreadProcessId, IsWindowVisible, PostMessageW, GW_OWNER, WM_CLOSE, WM_KEYDOWN,
        WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    };

    enum Target {
        App(u32),
        Popup(HWND),
    }

    fn find(target: Target) -> Option<HWND> {
        struct Search {
            target: Target,
            found: Option<HWND>,
        }
        unsafe extern "system" fn visit(window: HWND, search: LPARAM) -> BOOL {
            let search = unsafe { &mut *(search.0 as *mut Search) };
            if search.found.is_none() && unsafe { IsWindowVisible(window) }.as_bool() {
                let matched = match search.target {
                    Target::App(pid) => {
                        let mut actual = 0;
                        unsafe { GetWindowThreadProcessId(window, Some(&mut actual)) };
                        actual == pid
                    }
                    Target::Popup(owner) => unsafe { GetWindow(window, GW_OWNER) }
                        .is_ok_and(|candidate| candidate == owner),
                };
                if matched {
                    search.found = Some(window);
                }
            }
            BOOL::from(true)
        }
        let mut search = Search {
            target,
            found: None,
        };
        unsafe { EnumWindows(Some(visit), LPARAM(&raw mut search as isize)) }
            .expect("enumerating the visible host windows");
        search.found
    }

    fn scale(window: HWND) -> f64 {
        let mut client = RECT::default();
        unsafe { GetClientRect(window, &mut client) }.expect("the app window has a client area");
        f64::from(client.right) / f64::from(app::SIZE.0)
    }

    fn click(window: HWND, x: i32, y: i32) -> Result<(), String> {
        let at = LPARAM(((y as isize) << 16) | (x as isize & 0xFFFF));
        for (message, buttons) in [(WM_MOUSEMOVE, 0), (WM_LBUTTONDOWN, 1), (WM_LBUTTONUP, 0)] {
            unsafe { PostMessageW(Some(window), message, WPARAM(buttons), at) }
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    fn open_menu(window: HWND) -> Result<HWND, String> {
        let scale = scale(window);
        let at = |value: f32| (f64::from(value) * scale) as i32;
        click(window, at(app::BUTTON.0), at(app::BUTTON.1))?;
        wait_for("the menu's own window", || find(Target::Popup(window)))
    }

    fn gone(window: HWND) -> Result<(), String> {
        wait_for("the menu's window to close", || {
            find(Target::Popup(window)).is_none().then_some(())
        })
    }

    pub fn check() -> Result<(), String> {
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }
            .map_err(|error| error.to_string())?;
        let app = start(|_| {})?;
        let window = wait_for("the app window", || find(Target::App(app.child.id())))?;
        let button = scale(window);
        let over = LPARAM(
            (((f64::from(app::BUTTON.1) * button) as isize) << 16)
                | (f64::from(app::BUTTON.0) * button) as isize,
        );
        unsafe { PostMessageW(Some(window), WM_MOUSEMOVE, WPARAM(0), over) }
            .map_err(|error| error.to_string())?;
        line(&app, "hover true")?;
        let popup = open_menu(window)?;
        let (mut owner, mut menu) = (RECT::default(), RECT::default());
        unsafe { GetWindowRect(window, &mut owner) }.map_err(|error| error.to_string())?;
        unsafe { GetWindowRect(popup, &mut menu) }.map_err(|error| error.to_string())?;
        if menu.bottom <= owner.bottom {
            return Err(format!(
                "the menu {menu:?} does not leave the window {owner:?}"
            ));
        }
        if unsafe { GetForegroundWindow() } == popup {
            return Err("the menu's window took the keyboard from its owner".into());
        }
        let mut origin = POINT::default();
        assert!(unsafe { ClientToScreen(window, &mut origin) }.as_bool());
        let scale = scale(window);
        let screen = |value: f32| (f64::from(value) * scale) as i32;
        click(
            popup,
            origin.x + screen(app::ITEM.0) - menu.left,
            origin.y + screen(app::ITEM.1) - menu.top,
        )?;
        line(&app, "chose Duplicate")?;
        unsafe { PostMessageW(Some(window), WM_KEYDOWN, WPARAM(0x1B), LPARAM(1)) }
            .map_err(|error| error.to_string())?;
        line(&app, "closed Escape")?;
        gone(window)?;
        open_menu(window)?;
        click(window, 20, 20)?;
        line(&app, "closed OutsidePress")?;
        gone(window)?;
        unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) }
            .map_err(|error| error.to_string())
    }
}

#[cfg(target_os = "linux")]
mod native {
    use super::{app, line, start, wait_for};
    use aqua_shell_wayland::testing::{
        capture, Compositor, Options, VirtualKeyboard, VirtualPointer,
    };

    pub fn check() -> Result<(), String> {
        let Some(compositor) = Compositor::start_with(Options {
            config: vec![format!(
                "for_window [app_id=\"{}\"] floating enable",
                app::APP_ID
            )],
            ..Options::default()
        }) else {
            return Ok(());
        };
        let pointer = VirtualPointer::new(&compositor).expect("the virtual pointer binds");
        let mut keyboard = VirtualKeyboard::with_layout(&compositor, "us", "")
            .expect("the virtual keyboard binds");
        let app = start(|command| {
            command
                .env("XDG_RUNTIME_DIR", compositor.runtime_dir())
                .env("WAYLAND_DISPLAY", compositor.display())
                .env_remove("WAYLAND_SOCKET")
                .env_remove("DISPLAY");
        })?;
        let window = wait_for("the floating owner", || {
            compositor
                .view_rect(app::APP_ID)
                .filter(|rect| rect.height > 0)
        })?;
        let x = window.x as u32;
        let y = (window.y + window.height) as u32 - app::SIZE.1 as u32;
        let move_to = |at: (f32, f32)| {
            pointer
                .move_to(x + at.0 as u32, y + at.1 as u32)
                .expect("the pointer moves");
        };
        let click = |at| {
            move_to(at);
            pointer
                .press(VirtualPointer::LEFT)
                .and_then(|()| pointer.release(VirtualPointer::LEFT))
                .expect("the pointer clicks");
        };
        move_to(app::BUTTON);
        line(&app, "hover true")?;
        let beyond = || {
            let shot = capture(&compositor, false).expect("sway captures the output");
            let region = shot.region(x + app::ITEM.0 as u32, y + app::ITEM.1 as u32, 80);
            region.windows(2).any(|pair| pair[0] != pair[1])
        };
        let open = || {
            click(app::BUTTON);
            wait_for("the menu to paint beyond the owner", || {
                beyond().then_some(())
            })
        };
        let gone = || wait_for("the menu to disappear", || (!beyond()).then_some(()));
        open()?;
        click(app::ITEM);
        line(&app, "chose Duplicate")?;
        keyboard.tap(1).expect("Escape is sent to the owner");
        line(&app, "closed Escape")?;
        gone()?;
        open()?;
        click((20.0, 20.0));
        line(&app, "closed OutsidePress")?;
        gone()?;
        open()?;
        compositor
            .command("workspace number 2")
            .expect("the owner loses focus");
        line(&app, "closed OutsidePress")?;
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod native {
    use super::{app, line, start, wait_for};
    use aqua_a11y_ax::testing::{self, Element};
    use aqua_core::Modifiers;
    use aqua_shell_appkit::testing::inject::{Button, Motion};
    use aqua_shell_appkit::testing::post;
    use aqua_shell_appkit::testing::screen::windows_of;
    use aqua_shell_appkit::testing::{available, Facility};

    pub fn check() -> Result<(), String> {
        if !available(Facility::WindowServer) || !available(Facility::PostEvent) {
            return Ok(());
        }
        let app = start(|_| {})?;
        let pid = app.child.id();
        let owner = wait_for("the owner", || {
            windows_of(pid)
                .into_iter()
                .find(|window| window.bounds.width == f64::from(app::SIZE.0))
        })?;
        let point = |at: (f32, f32)| {
            (
                owner.bounds.x + f64::from(at.0),
                owner.bounds.y + owner.bounds.height - f64::from(app::SIZE.1) + f64::from(at.1),
            )
        };
        let click = |at| {
            post::mouse_at(Button::Left, Motion::Moved, point(at), 0);
            post::mouse_at(Button::Left, Motion::Down, point(at), 1);
            post::mouse_at(Button::Left, Motion::Up, point(at), 1);
        };
        let popup = || {
            windows_of(pid)
                .into_iter()
                .find(|window| window.number != owner.number)
        };
        let open = || {
            click(app::BUTTON);
            wait_for("the menu to open beyond the owner", || {
                popup().filter(|window| {
                    window.bounds.y + window.bounds.height > owner.bounds.y + owner.bounds.height
                })
            })
        };
        let gone = || wait_for("the menu to disappear", || popup().is_none().then_some(()));
        post::mouse_at(Button::Left, Motion::Moved, point(app::BUTTON), 0);
        line(&app, "hover true")?;
        open()?;
        if testing::available() {
            let reader = Element::application(pid);
            let window = wait_for("the owner on the AX tree", || {
                reader
                    .windows()
                    .into_iter()
                    .find(|entry| entry.title().as_deref() == Some(app::TITLE))
            })?;
            let item = wait_for("Duplicate on the owner's AX tree", || {
                window.find("AXButton", "Duplicate")
            })?;
            wait_for("the first menu item to have AX focus", || {
                reader
                    .focused()
                    .filter(|entry| entry.title().as_deref() == Some("Open"))
            })?;
            let hit = reader
                .element_at(point(app::ITEM))
                .map_err(|error| format!("{error:?}"))?;
            assert!(
                hit == item || hit.parent().as_ref() == Some(&item),
                "AX hit {hit:?} should be the detached item"
            );
        }
        click(app::ITEM);
        line(&app, "chose Duplicate")?;
        post::tap(53, Modifiers::NONE);
        line(&app, "closed Escape")?;
        gone()?;
        open()?;
        click((20.0, 20.0));
        line(&app, "closed OutsidePress")?;
        gone()
    }
}

fn main() {
    if std::env::var_os(app::CHILD).is_some() {
        app::run();
        return;
    }
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    match native::check() {
        Ok(()) => eprintln!("host_popups: ok"),
        Err(message) => {
            eprintln!("host_popups: FAILED: {message}");
            std::process::exit(1);
        }
    }
}
