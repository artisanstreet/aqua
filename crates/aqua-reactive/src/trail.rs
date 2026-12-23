use crate::NodeId;

#[derive(Clone, Copy)]
pub(crate) struct RunId(u64);

struct Run {
    effect: NodeId,
    during: Option<RunId>,
}

#[derive(Default)]
pub(crate) struct Trail {
    first: u64,
    runs: Vec<Run>,
}

impl Trail {
    pub fn begin(&mut self, effect: NodeId, during: Option<RunId>) -> Option<RunId> {
        if !cfg!(debug_assertions) {
            return None;
        }
        let id = RunId(self.first + self.runs.len() as u64);
        self.runs.push(Run { effect, during });
        Some(id)
    }

    pub fn clear(&mut self) {
        self.first += self.runs.len() as u64;
        self.runs.clear();
    }

    fn run(&self, id: RunId) -> Option<&Run> {
        let index = id.0.checked_sub(self.first)?;
        self.runs.get(usize::try_from(index).ok()?)
    }

    pub fn requeued_itself_again(&self, effect: NodeId, during: Option<RunId>) -> bool {
        std::iter::successors(during.and_then(|id| self.run(id)), |run| {
            self.run(run.during?)
        })
        .filter(|run| run.effect == effect)
        .nth(1)
        .is_some()
    }
}
