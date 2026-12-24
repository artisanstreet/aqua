use aqua_protocol::WindowId;
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Termination {
    #[default]
    Idle,
    Asked(BTreeSet<WindowId>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    Now,
    Later,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Undecided,
    Terminate,
    Cancel,
}

impl Termination {
    pub fn ask(open: &[WindowId]) -> (Termination, Reply) {
        match open.is_empty() {
            true => (Termination::Idle, Reply::Now),
            false => (
                Termination::Asked(open.iter().copied().collect()),
                Reply::Later,
            ),
        }
    }

    pub fn settle(self, open: &[WindowId]) -> (Termination, Verdict) {
        match self {
            Termination::Idle => (Termination::Idle, Verdict::Undecided),
            Termination::Asked(_) if open.is_empty() => (Termination::Idle, Verdict::Terminate),
            Termination::Asked(asked) if open.iter().any(|id| asked.contains(id)) => {
                (Termination::Idle, Verdict::Cancel)
            }
            asked @ Termination::Asked(_) => (asked, Verdict::Undecided),
        }
    }
}
