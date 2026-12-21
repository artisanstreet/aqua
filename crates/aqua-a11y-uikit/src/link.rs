#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextLink<V, N> {
    Idle,
    Editing(V),
    Linked(V, N),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkEvent<V, N> {
    Began(V, Option<N>),
    Ended,
    Focused(Option<N>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkChange<V, N> {
    Keep,
    Link(V, N),
    Unlink,
}

impl<V: Clone + Eq, N: Copy + Eq> TextLink<V, N> {
    pub fn step(&self, event: LinkEvent<V, N>) -> (Self, LinkChange<V, N>) {
        let next = match (self, event) {
            (_, LinkEvent::Ended) => Self::Idle,
            (_, LinkEvent::Began(view, focus)) => Self::editing(view, focus),
            (Self::Idle, LinkEvent::Focused(_)) => Self::Idle,
            (Self::Editing(view) | Self::Linked(view, _), LinkEvent::Focused(focus)) => {
                Self::editing(view.clone(), focus)
            }
        };
        let change = match (self, &next) {
            (before, after) if before == after => LinkChange::Keep,
            (_, Self::Linked(view, node)) => LinkChange::Link(view.clone(), *node),
            (Self::Linked(..), Self::Idle | Self::Editing(_)) => LinkChange::Unlink,
            (Self::Idle | Self::Editing(_), Self::Idle | Self::Editing(_)) => LinkChange::Keep,
        };
        (next, change)
    }

    fn editing(view: V, focus: Option<N>) -> Self {
        match focus {
            Some(node) => Self::Linked(view, node),
            None => Self::Editing(view),
        }
    }
}
