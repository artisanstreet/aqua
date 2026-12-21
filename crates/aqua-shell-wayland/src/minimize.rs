#[cfg(test)]
#[path = "../tests/unit/minimize.rs"]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Minimize {
    #[default]
    Shown,
    Asked,
    Minimized,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Configured {
    pub was_activated: bool,
    pub activated: bool,
    pub suspended: bool,
}

impl Minimize {
    pub(crate) fn configured(self, seen: Configured) -> Minimize {
        let regained_focus = seen.activated && !seen.was_activated;
        match (self, seen.suspended) {
            (Minimize::Asked, true) => Minimize::Minimized,
            (Minimize::Asked, false) if regained_focus => Minimize::Shown,
            (Minimize::Minimized, false) => Minimize::Shown,
            (state, _) => state,
        }
    }
}
