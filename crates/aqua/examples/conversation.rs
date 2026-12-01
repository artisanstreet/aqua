use aqua::state::{Collection, Scope};
use aqua::style::{px, Oklch, Size, Style};
use aqua::theme::{AppTheme, Appearance};
use aqua::ui::{Button, Container, Element, LiveList, Text};
use aqua::window::{Backdrop, LinuxBackdrop, MacosBackdrop, Vibrancy, Window, WindowsBackdrop};
use aqua::{App, Config};

#[derive(Clone, PartialEq)]
struct Message {
    text: String,
    unread: bool,
    sequence: u32,
}

#[derive(Clone, PartialEq)]
struct AppPalette {
    appearance: Appearance,
    surface: Oklch,
}

impl AppTheme for AppPalette {
    fn appearance(&self) -> Appearance {
        self.appearance
    }
}

fn conversation(scope: &Scope) -> Element {
    let messages = Collection::new(
        scope,
        (0..20_000u32).map(|sequence| {
            (
                sequence,
                Message {
                    text: format!("Message {sequence}: a retained conversation row."),
                    unread: sequence % 7 == 0,
                    sequence,
                },
            )
        }),
    )
    .expect("initial message keys are unique");
    let unread = messages.count_where(scope, |message| message.unread);
    let unread_only = scope.stored(false);
    let unread_label = scope.derive(|deps| {
        let count = deps.track(unread);
        move || format!("{} unread messages", count.get())
    });
    let query = messages.query(scope, |_| true, |message| message.sequence);

    let filter_query = query;
    let filter = Button::builder()
        .on_activate(move || {
            let enabled = !unread_only.get();
            unread_only.set(enabled);
            let _ = filter_query.configure(
                move |message| !enabled || message.unread,
                |message| message.sequence,
            );
        })
        .child(Text::new("Toggle unread filter"));

    let streaming = messages;
    let append = Button::builder()
        .on_activate(move || {
            if let Some(message) = streaming.get(&0) {
                let mut next = (*message).clone();
                next.text.push_str(" another token");
                let _ = streaming.update(&0, next);
            }
        })
        .child(Text::new("Append token to first message"));

    let mark_read = Button::builder()
        .on_activate(move || {
            let _ = messages.update_field(
                &0,
                false,
                |message| message.unread,
                |message, unread| message.unread = unread,
            );
        })
        .child(Text::new("Mark first message read"));

    let list = LiveList::query(query, |owner, _, record| {
        let text = owner.derive(|deps| {
            let msg = deps.track(record);
            move || msg.get().text.clone()
        });
        Text::new(text)
            .build()
            .layout_boundary(Size::new(800.0, 32.0))
    })
    .styles([Style::new().width(px(840.0)).height(px(500.0))]);

    Container::column()
        .gap(12)
        .padding(20)
        .child(Text::new(unread_label))
        .child(
            Container::row()
                .gap(16)
                .children([filter, append, mark_read]),
        )
        .child(list)
        .into()
}

fn main() -> Result<(), aqua::Error> {
    let headless = std::env::args().any(|argument| argument == "--headless");
    let bg = Oklch::new(0.18, 0.008, 260.0);
    App::new()
        .config(
            Config::new("com.artisanstreet.conversation")
                .headless(headless)
                .window(
                    Window::new()
                        .title("Aqua — Persistent conversation")
                        .size(px(900.0), px(640.0))
                        .appearance(Appearance::Dark)
                        .backdrop(
                            Backdrop::solid(bg)
                                .windows(WindowsBackdrop::Mica)
                                .macos(MacosBackdrop::Vibrancy(Vibrancy::UnderWindow))
                                .linux(LinuxBackdrop::Solid(bg))
                                .fallback(bg),
                        ),
                ),
        )
        .with_theme(AppPalette {
            appearance: Appearance::Dark,
            surface: bg,
        })
        .run(conversation)
}
