use aqua_reactive::{ReadSignal, Scope, WriteSignal};

use crate::config::Theme as ChromeTheme;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    pub const fn preference(self) -> aqua_protocol::window::ThemePreference {
        use aqua_protocol::window::ThemePreference;
        match self {
            Self::System => ThemePreference::Unknown,
            Self::Light => ThemePreference::Light,
            Self::Dark => ThemePreference::Dark,
        }
    }
    pub(crate) const fn into_chrome(self) -> ChromeTheme {
        match self {
            Appearance::System => ChromeTheme::System,
            Appearance::Light => ChromeTheme::Light,
            Appearance::Dark => ChromeTheme::Dark,
        }
    }
}

pub trait AppTheme: Clone + PartialEq + 'static {
    fn appearance(&self) -> Appearance;
}

pub use AppTheme as Theme;

pub struct ThemeHandle<T> {
    current: ReadSignal<T>,
    set: WriteSignal<T>,
}

impl<T> Clone for ThemeHandle<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for ThemeHandle<T> {}

impl<T: AppTheme> ThemeHandle<T> {
    #[must_use]
    pub fn signal(&self) -> ReadSignal<T> {
        self.current
    }

    #[must_use]
    pub fn get(&self) -> T {
        self.current.get()
    }

    pub fn set(&self, next: T) {
        self.set.set(next);
    }

    pub fn update(&self, f: impl FnOnce(&mut T)) {
        self.set.update(f);
    }

    #[must_use]
    pub fn appearance(&self) -> Appearance {
        self.current.with(AppTheme::appearance)
    }
}

#[must_use]
pub fn provide_theme<T: AppTheme>(scope: &Scope, initial: T) -> ThemeHandle<T> {
    let (current, set) = scope.signal(initial);
    scope.provide((current, set));
    ThemeHandle { current, set }
}
