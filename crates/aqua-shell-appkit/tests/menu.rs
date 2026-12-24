#[cfg(target_os = "macos")]
mod support;

fn main() {
    #[cfg(target_os = "macos")]
    support::main(&cases::ALL);
    #[cfg(not(target_os = "macos"))]
    println!("menu: skipped; requires macOS");
}

#[cfg(target_os = "macos")]
mod cases {
    use super::support::{self, case, inputs, script, stage, Case};
    use aqua_core::{
        ClipboardCommand, EditCommand, EditingConventions, InputEvent, KeyEvent, Modifiers,
    };
    use aqua_shell_appkit::menu::{set_menu_bar, Item, Menu, MenuBar, Shortcut};
    use aqua_shell_appkit::testing::inject::{self, Keystroke};
    use aqua_shell_appkit::testing::{self, desktop};
    use aqua_shell_appkit::Window;
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    pub const ALL: [Case; 2] = [
        case("the_edit_menu_reaches_the_focused_window", edit_menu),
        case(
            "an_app_menu_runs_its_action_from_the_menu_and_its_shortcut",
            app_menu,
        ),
    ];

    const LIMIT: Duration = Duration::from_secs(20);

    fn presses(log: &[support::Entry]) -> Vec<KeyEvent> {
        inputs(log)
            .into_iter()
            .filter_map(|input| match input {
                InputEvent::KeyDown(key) => Some(key),
                _ => None,
            })
            .collect()
    }

    fn edit_menu() {
        if !support::appkit() {
            return;
        }
        let window = Window::create(&support::options("edit", (320.0, 240.0))).expect("window");
        let log = script(
            LIMIT,
            vec![
                stage("activate", testing::activate, move |_| {
                    window.is_foreground() && Window::engaged() == Some(window)
                }),
                stage(
                    "choose",
                    || {
                        for title in ["Undo", "Redo", "Cut", "Copy", "Paste", "Select All"] {
                            assert!(desktop::choose_menu_item(title), "{title} is greyed out");
                        }
                    },
                    |cx| presses(cx.recent()).len() == 6,
                ),
            ],
        );
        let keys = presses(&log);
        let mac = EditingConventions::Mac;
        assert_eq!(mac.edit_command(&keys[0]), Some(EditCommand::Undo));
        assert_eq!(mac.edit_command(&keys[1]), Some(EditCommand::Redo));
        assert_eq!(mac.clipboard_command(&keys[2]), Some(ClipboardCommand::Cut));
        assert_eq!(
            mac.clipboard_command(&keys[3]),
            Some(ClipboardCommand::Copy)
        );
        assert_eq!(
            mac.clipboard_command(&keys[4]),
            Some(ClipboardCommand::Paste)
        );
        assert_eq!(mac.edit_command(&keys[5]), Some(EditCommand::SelectAll));
    }

    fn app_menu() {
        if !support::appkit() {
            return;
        }
        let window = Window::create(&support::options("menu", (320.0, 240.0))).expect("window");
        let runs = Rc::new(Cell::new(0));
        let count = runs.clone();
        set_menu_bar(MenuBar::new([
            Menu::application(),
            Menu::new(
                "File",
                [Item::action(
                    "Save",
                    Some(Shortcut::command('s')),
                    move || count.set(count.get() + 1),
                )],
            ),
        ]));
        let stroke = |code, letter| Keystroke {
            code,
            characters: letter,
            ignoring_modifiers: letter,
            modifiers: Modifiers::LOGO,
            repeat: false,
        };
        let log = script(
            LIMIT,
            vec![
                stage("activate", testing::activate, move |_| {
                    window.is_foreground() && Window::engaged() == Some(window)
                }),
                stage(
                    "save twice, then a key no menu owns",
                    move || {
                        assert!(desktop::choose_menu_item("Save"));
                        inject::key_down(window, stroke(1, "s"));
                        inject::key_down(window, stroke(31, "o"));
                    },
                    |cx| !presses(cx.recent()).is_empty(),
                ),
            ],
        );
        assert_eq!(runs.get(), 2);
        let typed: Vec<_> = presses(&log).into_iter().map(|key| key.key).collect();
        assert_eq!(typed, [aqua_core::Key::Char('o')]);
    }
}
