use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

pub type SubmissionWaker = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket(u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Flight {
    #[default]
    Landed,
    Airborne(Ticket),
    Lost,
    Repaint,
    Faulted(Ticket),
}

#[derive(Default)]
struct State {
    issued: u64,
    flight: Flight,
    latency: Option<Duration>,
    waker: Option<SubmissionWaker>,
}

#[derive(Default)]
pub struct Submissions {
    state: Mutex<State>,
}

impl Submissions {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .expect("invariant: no submission observer panics while holding the lock")
    }

    pub fn pending(&self) -> bool {
        matches!(
            self.lock().flight,
            Flight::Airborne(_) | Flight::Faulted(_) | Flight::Lost
        )
    }

    pub fn needs_repaint(&self) -> bool {
        self.lock().flight == Flight::Repaint
    }

    pub fn latency(&self) -> Option<Duration> {
        self.lock().latency
    }

    pub fn set_waker(&self, waker: SubmissionWaker) {
        self.lock().waker = Some(waker);
    }

    pub fn begin(&self) -> Ticket {
        let mut state = self.lock();
        state.issued += 1;
        let ticket = Ticket(state.issued);
        state.flight = Flight::Airborne(ticket);
        ticket
    }

    pub fn finish(&self, ticket: Ticket, latency: Duration) {
        let waker = {
            let mut state = self.lock();
            state.flight = match state.flight {
                Flight::Airborne(active) if active == ticket => Flight::Landed,
                Flight::Faulted(active) if active == ticket => Flight::Repaint,
                _ => return,
            };
            state.latency = Some(latency);
            state.waker.clone()
        };
        if let Some(waker) = waker {
            waker();
        }
    }

    pub(crate) fn lost(&self) {
        let mut state = self.lock();
        state.flight = Flight::Lost;
        state.latency = None;
    }

    pub(crate) fn repaint(&self) {
        let waker = {
            let mut state = self.lock();
            state.flight = match state.flight {
                Flight::Airborne(ticket) | Flight::Faulted(ticket) => Flight::Faulted(ticket),
                Flight::Lost | Flight::Repaint | Flight::Landed => Flight::Repaint,
            };
            state.waker.clone()
        };
        if let Some(waker) = waker {
            waker();
        }
    }

    pub fn abandon(&self) {
        let waker = {
            let mut state = self.lock();
            state.flight = Flight::Landed;
            state.latency = None;
            state.waker.clone()
        };
        if let Some(waker) = waker {
            waker();
        }
    }
}
