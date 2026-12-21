use std::collections::BTreeMap;

use aqua_protocol::WindowId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneSupport {
    Single,
    Multiple,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SessionId(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Placement {
    Waiting,
    Requested,
    Connected(SessionId),
    Asleep(SessionId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Place {
        window: WindowId,
        session: SessionId,
    },
    Request(WindowId),
    Reactivate(SessionId),
    Close(SessionId),
    AskToClose(WindowId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scenes {
    support: SceneSupport,
    connected: Vec<SessionId>,
    placements: BTreeMap<WindowId, Placement>,
}

impl Scenes {
    #[must_use]
    pub const fn new(support: SceneSupport) -> Self {
        Self {
            support,
            connected: Vec::new(),
            placements: BTreeMap::new(),
        }
    }

    fn vacant(&self) -> Option<SessionId> {
        self.connected
            .iter()
            .find(|session| self.windows_on(session).is_empty())
            .cloned()
    }

    fn place(&mut self, window: WindowId, session: SessionId) -> Command {
        self.placements
            .insert(window, Placement::Connected(session.clone()));
        Command::Place { window, session }
    }

    fn settle(&mut self, window: WindowId) -> Option<Command> {
        match (self.vacant(), self.connected.first().cloned(), self.support) {
            (Some(session), _, _) | (None, Some(session), SceneSupport::Single) => {
                Some(self.place(window, session))
            }
            (None, Some(_), SceneSupport::Multiple) => {
                self.placements.insert(window, Placement::Requested);
                Some(Command::Request(window))
            }
            (None, None, _) => {
                self.placements.insert(window, Placement::Waiting);
                None
            }
        }
    }

    pub fn shown(&mut self, window: WindowId) -> Option<Command> {
        match self.placements.get(&window) {
            Some(Placement::Connected(session)) => Some(Command::Place {
                window,
                session: session.clone(),
            }),
            Some(Placement::Asleep(session)) => Some(Command::Reactivate(session.clone())),
            Some(Placement::Requested) => None,
            Some(Placement::Waiting) | None => self.settle(window),
        }
    }

    fn find(&self, wanted: impl Fn(&Placement) -> bool) -> Vec<WindowId> {
        self.placements
            .iter()
            .filter(|(_, placement)| wanted(placement))
            .map(|(window, _)| *window)
            .collect()
    }

    fn tenants(&self, session: &SessionId, asked: Option<WindowId>) -> Vec<WindowId> {
        let returning =
            self.find(|placement| matches!(placement, Placement::Asleep(on) if on == session));
        if !returning.is_empty() {
            return returning;
        }
        let homeless = self.find(|placement| match placement {
            Placement::Waiting | Placement::Requested => true,
            Placement::Asleep(_) => self.support == SceneSupport::Single,
            Placement::Connected(_) => false,
        });
        asked
            .filter(|asked| homeless.contains(asked))
            .or_else(|| homeless.first().copied())
            .into_iter()
            .collect()
    }

    pub fn connected(&mut self, session: SessionId, asked: Option<WindowId>) -> Vec<Command> {
        let tenants = self.tenants(&session, asked);
        let surplus = tenants.is_empty() && !self.placements.is_empty();
        if surplus && self.support == SceneSupport::Multiple {
            return vec![Command::Close(session)];
        }
        self.connected.push(session.clone());
        let mut commands: Vec<Command> = tenants
            .into_iter()
            .map(|window| self.place(window, session.clone()))
            .collect();
        let left = self.find(|placement| match placement {
            Placement::Waiting => true,
            Placement::Asleep(_) => self.support == SceneSupport::Single,
            Placement::Requested | Placement::Connected(_) => false,
        });
        commands.extend(left.into_iter().filter_map(|window| self.settle(window)));
        commands
    }

    pub fn refused(&mut self, window: WindowId) -> Option<Command> {
        match (
            self.placements.get(&window),
            self.connected.first().cloned(),
        ) {
            (Some(Placement::Requested), Some(session)) => Some(self.place(window, session)),
            (Some(Placement::Requested), None) => {
                self.placements.insert(window, Placement::Waiting);
                None
            }
            _ => None,
        }
    }

    pub fn disconnected(&mut self, session: &SessionId) -> Vec<WindowId> {
        self.connected.retain(|connected| connected != session);
        let sleeping = self.windows_on(session);
        for window in &sleeping {
            self.placements
                .insert(*window, Placement::Asleep(session.clone()));
        }
        sleeping
    }

    pub fn discarded(&mut self, session: &SessionId) -> Vec<Command> {
        self.connected.retain(|connected| connected != session);
        let lost = self.find(|placement| {
            matches!(placement, Placement::Asleep(on) | Placement::Connected(on) if on == session)
        });
        let others = self.placements.len() > lost.len();
        lost.into_iter()
            .filter_map(|window| match (others, self.support) {
                (true, SceneSupport::Multiple) => {
                    self.placements.remove(&window);
                    Some(Command::AskToClose(window))
                }
                (false, _) | (true, SceneSupport::Single) => {
                    self.placements.insert(window, Placement::Waiting);
                    None
                }
            })
            .collect()
    }

    pub fn withdrawn(&mut self, window: WindowId) -> Option<Command> {
        let (Placement::Connected(session) | Placement::Asleep(session)) =
            self.placements.remove(&window)?
        else {
            return None;
        };
        let shared = self
            .placements
            .values()
            .any(|placement| matches!(placement, Placement::Connected(on) | Placement::Asleep(on) if *on == session));
        (!shared && !self.placements.is_empty() && self.support == SceneSupport::Multiple).then(
            || {
                self.connected.retain(|connected| *connected != session);
                Command::Close(session)
            },
        )
    }

    #[must_use]
    pub fn activation(&self, window: WindowId) -> Option<SessionId> {
        match (self.support, self.placements.get(&window)) {
            (
                SceneSupport::Multiple,
                Some(Placement::Connected(session) | Placement::Asleep(session)),
            ) => Some(session.clone()),
            _ => None,
        }
    }

    #[must_use]
    pub fn session_of(&self, window: WindowId) -> Option<&SessionId> {
        match self.placements.get(&window) {
            Some(Placement::Connected(session)) => Some(session),
            Some(Placement::Asleep(_) | Placement::Waiting | Placement::Requested) | None => None,
        }
    }

    #[must_use]
    pub fn windows_on(&self, session: &SessionId) -> Vec<WindowId> {
        self.find(|placement| matches!(placement, Placement::Connected(on) if on == session))
    }
}
