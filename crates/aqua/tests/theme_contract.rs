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
