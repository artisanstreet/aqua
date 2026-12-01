use std::cell::RefCell;
use std::rc::Rc;

use aqua::state::Scope;
use aqua::theme::{Appearance, Theme};
use aqua::ui::Text;
use aqua::{App, Config};

#[derive(Clone, PartialEq)]
struct Palette(Appearance, &'static str);

impl Theme for Palette {
    fn appearance(&self) -> Appearance {
        self.0
    }
}

#[test]
fn changing_a_custom_palette_updates_the_scoped_theme() {
    let observed = Rc::new(RefCell::new(Vec::new()));
    let result = observed.clone();
    App::new()
        .config(Config::new("com.artisanstreet.theme-test").headless(true))
        .with_theme(Palette(Appearance::Light, "day"))
        .run(move |scope: &Scope| {
            let child = scope.child();
            let theme = child.theme::<Palette>();
            result.borrow_mut().push(theme.get().1);
            child
                .set_theme::<Palette>()
                .set(Palette(Appearance::Dark, "night"));
            result.borrow_mut().push(scope.theme::<Palette>().get().1);
            Text::new(theme.get().1)
        })
        .unwrap();
    assert_eq!(&*observed.borrow(), &["day", "night"]);
}

#[cfg(feature = "testing")]
#[test]
fn primary_shortcut_filters_the_mounted_query() {
    use aqua::input::{InputEvent, Key, KeyEvent, Shortcut};
    use aqua::state::Collection;
    use aqua::style::{px, Align, Size, Style};
    use aqua::testing::TestApp;
    use aqua::ui::{Button, Container, LiveList};

    let shortcut = Shortcut::primary(Key::Char('u'));
    let filtered = Rc::new(RefCell::new(Vec::new()));
    let result = Rc::clone(&filtered);
    let mut app = TestApp::mount(move |scope| {
        let items = Collection::new(scope, [(1u32, false), (2, true)]).unwrap();
        let query = items.query(scope, |_| true, |item| *item);
        let list = LiveList::query(query, |owner, _, record| {
            let label = owner.derive(|deps| {
                let item = deps.track(record);
                move || item.get().to_string()
            });
            Text::new(label).layout_boundary(Size::new(120.0, 32.0))
        })
        .style(Style::new().height(px(96.0)));
        Container::column()
            .gap(px(8.0))
            .align(Align::Stretch)
            .child(
                Button::new("Unread")
                    .shortcut(shortcut)
                    .on_activate(move || {
                        query.configure(|item| *item, |item| *item).unwrap();
                        *result.borrow_mut() = query.keys();
                    }),
            )
            .child(list)
    })
    .unwrap();
    let size = Size::new(200.0, 160.0);
    app.frame(size, 1.0).unwrap();
    app.input(&InputEvent::KeyDown(KeyEvent {
        key: shortcut.key,
        modifiers: shortcut.modifiers,
        repeat: false,
    }));
    app.frame(size, 1.0).unwrap();
    assert_eq!(*filtered.borrow(), vec![2]);
}
