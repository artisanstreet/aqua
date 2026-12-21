use aqua_core::{EditMenu, Modifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Application,
    TextResponder,
    Menu(EditMenu),
}

impl Action {
    pub fn chord(self) -> (char, Modifiers) {
        match self {
            Self::Undo => ('z', Modifiers::LOGO),
            Self::Redo => ('z', Modifiers::LOGO.union(Modifiers::SHIFT)),
            Self::Cut => ('x', Modifiers::LOGO),
            Self::Copy => ('c', Modifiers::LOGO),
            Self::Paste => ('v', Modifiers::LOGO),
            Self::SelectAll => ('a', Modifiers::LOGO),
        }
    }

    pub fn enabled(self, target: Target, can_paste: impl FnOnce() -> bool) -> bool {
        match target {
            Target::Application => true,
            Target::TextResponder => matches!(self, Self::Undo | Self::Redo),
            Target::Menu(EditMenu::Reading) => self == Self::Copy,
            Target::Menu(EditMenu::Field {
                selected,
                filled,
                secret,
            }) => match self {
                Self::Undo | Self::Redo => true,
                Self::Cut | Self::Copy => selected && !secret,
                Self::Paste => can_paste(),
                Self::SelectAll => filled && !selected,
            },
        }
    }
}
