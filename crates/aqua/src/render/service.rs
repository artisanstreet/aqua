use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::thread::JoinHandle;
use std::time::Duration;
#[cfg(target_arch = "wasm32")]
use std::{cell::RefCell, rc::Rc};
use web_time::Instant as WallInstant;

use aqua_protocol::{
    Feedback, FrameId, Instant, RenderCommand, RenderEvent, RenderInput, RenderWake, WakeCause,
};
use aqua_runtime::RenderSide;
use aqua_transport::{Notify, Receiver, RecvError, Sender};

use super::host::{epoch_ns, Clock, FrameTarget, RenderStats, Repaint, TargetInit};
use super::wake::Signal;

const DRAIN_LIMIT: usize = 4096;
const MAX_PENDING_POLLS: u32 = 60;
#[cfg(not(target_arch = "wasm32"))]
const REMOVE_TIMEOUT: Duration = Duration::from_secs(3);

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub struct NewSlot {
    pub commands: Receiver<Vec<RenderCommand>>,
    pub events: Sender<RenderEvent>,
    pub init: TargetInit,
    pub clock: Clock,
    pub interval: Duration,
    pub stats: Arc<RenderStats>,
}

enum Control {
    Add(u64, Box<NewSlot>),
    Remove(u64, SyncSender<Option<RenderSide>>),
    Shutdown,
}

#[derive(Default)]
struct Shared {
    signal: Signal,
    control: Mutex<VecDeque<Control>>,
}

static NEXT_SLOT: AtomicU64 = AtomicU64::new(0);

impl Shared {
    fn push(&self, control: Control) {
        locked(&self.control).push_back(control);
        self.signal.notify();
    }
}

#[derive(Clone)]
pub struct ServiceHandle {
    shared: Arc<Shared>,
    #[cfg(target_arch = "wasm32")]
    slots: Rc<RefCell<Vec<Slot>>>,
}

impl ServiceHandle {
    pub fn add(&self, slot: NewSlot) -> u64 {
        let id = NEXT_SLOT.fetch_add(1, Ordering::Relaxed);
        self.shared.push(Control::Add(id, Box::new(slot)));
        id
    }

    pub fn remove(&self, slot: u64) -> Option<RenderSide> {
        let (reply, receiver) = sync_channel(1);
        self.shared.push(Control::Remove(slot, reply));
        #[cfg(target_arch = "wasm32")]
        apply_controls(&self.shared, &mut self.slots.borrow_mut());
        #[cfg(target_arch = "wasm32")]
        let removed = receiver.try_recv();
        #[cfg(not(target_arch = "wasm32"))]
        let removed = receiver.recv_timeout(REMOVE_TIMEOUT);
        removed.ok().flatten()
    }

    pub fn wake(&self) {
        self.shared.signal.notify();
    }

    pub fn notifier(&self) -> Notify {
        let shared = self.shared.clone();
        Arc::new(move || shared.signal.notify())
    }
}

pub struct RenderService {
    shared: Arc<Shared>,
    #[cfg(not(target_arch = "wasm32"))]
    thread: Option<JoinHandle<()>>,
    #[cfg(target_arch = "wasm32")]
    slots: Rc<RefCell<Vec<Slot>>>,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, PartialEq, Eq)]
pub enum Turn {
    Shutdown,
    Wait(Wake),
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub struct RenderLoop {
    shared: Arc<Shared>,
    slots: Vec<Slot>,
}

#[cfg(not(target_arch = "wasm32"))]
impl RenderLoop {
    fn serving(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            slots: Vec::new(),
        }
    }

    pub fn handle(&self) -> ServiceHandle {
        ServiceHandle {
            shared: self.shared.clone(),
        }
    }

    pub fn turn(&mut self, now: WallInstant) -> Turn {
        match apply_controls(&self.shared, &mut self.slots) {
            true => Turn::Shutdown,
            false => Turn::Wait(tick_slots(&mut self.slots, now)),
        }
    }

    fn serve(mut self) {
        crate::native::raise_thread_priority();
        loop {
            let now = WallInstant::now();
            match crate::native::autorelease_scope(|| self.turn(now)) {
                Turn::Shutdown => break,
                Turn::Wait(Wake::OnEvent) => self.shared.signal.wait(None),
                Turn::Wait(Wake::At(at)) if at <= now => {}
                Turn::Wait(Wake::At(at)) => self.shared.signal.wait(Some(at - now)),
            }
        }
    }
}

impl RenderService {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new() -> std::io::Result<Self> {
        let shared = Arc::new(Shared::default());
        let serving = shared.clone();
        let thread = std::thread::Builder::new()
            .name("aqua-render".into())
            .spawn(move || RenderLoop::serving(serving).serve())?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    #[cfg(target_arch = "wasm32")]
    pub fn new() -> std::io::Result<Self> {
        Ok(Self {
            shared: Arc::default(),
            slots: Rc::default(),
        })
    }

    #[cfg(target_arch = "wasm32")]
    pub fn frame(&self, interval: Option<Duration>) -> Option<WallInstant> {
        let mut slots = self.slots.borrow_mut();
        if apply_controls(&self.shared, &mut slots) {
            return None;
        }
        if let Some(interval) = interval {
            for slot in slots.iter_mut() {
                slot.interval = interval;
            }
        }
        match tick_slots(&mut slots, WallInstant::now()) {
            Wake::At(at) => Some(at),
            Wake::OnEvent => None,
        }
    }

    pub fn handle(&self) -> ServiceHandle {
        ServiceHandle {
            shared: self.shared.clone(),
            #[cfg(target_arch = "wasm32")]
            slots: self.slots.clone(),
        }
    }
}

impl Drop for RenderService {
    fn drop(&mut self) {
        self.shared.push(Control::Shutdown);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

enum Stage {
    Pending(TargetInit),
    Running(Box<dyn FrameTarget>),
    Dead { reported: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pending {
    Settled,
    Continuous,
    At(WallInstant),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    At(WallInstant),
    OnEvent,
}

impl Wake {
    fn or_sooner(self, other: Self) -> Self {
        match (self, other) {
            (Wake::At(left), Wake::At(right)) => Wake::At(left.min(right)),
            (Wake::At(at), Wake::OnEvent) | (Wake::OnEvent, Wake::At(at)) => Wake::At(at),
            (Wake::OnEvent, Wake::OnEvent) => Wake::OnEvent,
        }
    }
}

enum Status {
    Closed,
    Ran,
    Waiting(Wake),
}

#[derive(Debug)]
struct Deadlines {
    repaint: Option<WallInstant>,
    wake: Option<WallInstant>,
    trim: Option<WallInstant>,
    maintenance: Option<WallInstant>,
}

impl Deadlines {
    fn wake(&self) -> Wake {
        [self.repaint, self.wake, self.trim, self.maintenance]
            .into_iter()
            .flatten()
            .min()
            .map_or(Wake::OnEvent, Wake::At)
    }
}

fn due(at: Option<WallInstant>, now: WallInstant) -> bool {
    at.is_some_and(|at| at <= now)
}

struct Execution {
    feedback: Vec<Feedback>,
    scenes: u64,
    late_commands: bool,
}

struct Slot {
    id: u64,
    commands: Receiver<Vec<RenderCommand>>,
    events: Sender<RenderEvent>,
    side: RenderSide,
    stage: Stage,
    clock: Clock,
    interval: Duration,
    stats: Arc<RenderStats>,
    inbox: Vec<RenderCommand>,
    wake: RenderWake,
    pending: Pending,
    polls: u32,
    quiet: bool,
    not_before: Option<WallInstant>,
    presented_last: bool,
    unshown: bool,
    paced: bool,
    seen_arrivals: u64,
    last_frame: FrameId,
    hidden_seen: bool,
    cause: super::runs::RunCause,
}

#[cfg(target_arch = "wasm32")]
fn thread_token() -> u64 {
    1
}

#[cfg(not(target_arch = "wasm32"))]
fn thread_token() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::thread::current().id().hash(&mut hasher);
    hasher.finish() | 1
}

fn drain(receiver: &mut Receiver<Vec<RenderCommand>>, into: &mut Vec<RenderCommand>) -> bool {
    loop {
        if into.len() >= DRAIN_LIMIT {
            return false;
        }
        match receiver.try_recv() {
            Ok(batch) => into.extend(batch),
            Err(RecvError::Disconnected) => return true,
            Err(_) => return false,
        }
    }
}

impl Slot {
    fn new(id: u64, new: NewSlot) -> Self {
        Self {
            id,
            commands: new.commands,
            events: new.events,
            side: RenderSide::new(),
            stage: Stage::Pending(new.init),
            clock: new.clock,
            interval: new.interval,
            stats: new.stats,
            inbox: Vec::new(),
            wake: RenderWake::NextFrame(WakeCause::FirstFrame),
            pending: Pending::Settled,
            polls: 0,
            quiet: false,
            not_before: None,
            presented_last: false,
            unshown: false,
            paced: false,
            seen_arrivals: 0,
            last_frame: 0,
            hidden_seen: false,
            cause: super::runs::RunCause::default(),
        }
    }

    fn present_time(&self) -> Instant {
        (self.clock)() + self.interval
    }

    fn start(&mut self) -> bool {
        match std::mem::replace(&mut self.stage, Stage::Dead { reported: false }) {
            Stage::Pending(init) => match init() {
                Ok(target) => {
                    self.paced = target.paced();
                    self.stage = Stage::Running(target);
                    true
                }
                Err(message) => {
                    eprintln!("aqua: render target failed: {message}");
                    false
                }
            },
            Stage::Running(target) => {
                self.stage = Stage::Running(target);
                true
            }
            dead @ Stage::Dead { .. } => {
                self.stage = dead;
                false
            }
        }
    }

    fn wake_deadline(&self, now: WallInstant) -> Option<WallInstant> {
        match self.wake {
            RenderWake::Idle => None,
            RenderWake::NextFrame(_) => Some(now),
            RenderWake::At(at, _) => Some(now + at.saturating_duration_since(self.present_time())),
        }
    }

    fn startup_step(&mut self) -> bool {
        match &mut self.stage {
            Stage::Running(target) if target.startup_pending() => {
                target.startup_step();
                true
            }
            _ => false,
        }
    }

    fn trim_deadline(&mut self, now: WallInstant) -> Option<WallInstant> {
        match &mut self.stage {
            Stage::Running(target) => target.trim_in().map(|after| now + after),
            Stage::Pending(_) | Stage::Dead { .. } => None,
        }
    }

    fn trim_due(&mut self, now: WallInstant) -> bool {
        due(self.trim_deadline(now), now)
    }

    fn trim(&mut self, now: WallInstant) {
        let Stage::Running(target) = &mut self.stage else {
            return;
        };
        let started = WallInstant::now();
        let feedback = target.trim();
        self.announce(feedback);
        self.record(super::runs::RunCause {
            trim: true,
            ..super::runs::RunCause::default()
        });
        assert!(
            !self.trim_due(now),
            "invariant: window {} has no trim due after trimming",
            self.id
        );
        if crate::mem_probe::memory_report_enabled() {
            eprintln!(
                "aqua-trim: window {} trim pass {:.2} ms",
                self.id,
                started.elapsed().as_secs_f64() * 1e3
            );
        }
    }

    fn announce(&mut self, feedback: Vec<Feedback>) -> bool {
        let mut presented = false;
        for feedback in feedback {
            let event = self.side.feedback(feedback);
            presented |= matches!(event, RenderEvent::Presented(_));
            if self.events.send(event).is_err() {
                break;
            }
        }
        presented
    }

    fn deadlines(&mut self, now: WallInstant, hidden: bool) -> Deadlines {
        Deadlines {
            repaint: match (hidden, self.pending) {
                (true, _) | (_, Pending::Settled) => None,
                (false, Pending::Continuous) => Some(now),
                (false, Pending::At(at)) => Some(at),
            },
            wake: self.wake_deadline(now),
            trim: self.trim_deadline(now),
            maintenance: match &mut self.stage {
                Stage::Running(target) => target.maintenance_in().map(|after| now + after),
                _ => None,
            },
        }
    }

    fn tick(&mut self, now: WallInstant) -> Status {
        #[cfg(target_arch = "wasm32")]
        if self.stats.hidden.load(Ordering::Acquire) {
            if !self.hidden_seen
                && let Stage::Running(target) = &mut self.stage
            {
                target.visibility(true);
                self.hidden_seen = true;
                if self.trim_due(now) {
                    self.trim(now);
                }
            }
            return Status::Waiting(Wake::OnEvent);
        }

        let closed = drain(&mut self.commands, &mut self.inbox);
        if closed && self.inbox.is_empty() {
            return Status::Closed;
        }
        let arrivals = self.stats.arrivals.load(Ordering::Acquire);
        let arrived = arrivals != self.seen_arrivals;
        let requested = self.stats.trim.swap(false, Ordering::AcqRel);
        let hidden = self.stats.hidden.load(Ordering::Acquire);
        let visibility = hidden != self.hidden_seen;
        let uncovered = visibility && !hidden && self.unshown;
        let deadlines = self.deadlines(now, hidden);
        let maintenance = due(deadlines.maintenance, now) && self.inbox.is_empty() && !arrived;
        let cause = super::runs::RunCause {
            arrived: arrived || uncovered,
            repaint: due(deadlines.repaint, now),
            wake: self.wake.cause().filter(|_| due(deadlines.wake, now)),
            inbox: !self.inbox.is_empty(),
            visibility,
            ..super::runs::RunCause::default()
        };
        let urgent = maintenance
            || cause.arrived
            || cause.repaint
            || cause.wake.is_some()
            || cause.inbox
            || cause.visibility;
        let held = self.not_before.filter(|at| urgent && *at > now);
        let ran = urgent && held.is_none();
        if ran {
            self.cause = cause;
            self.cause.repaint |= maintenance && self.maintain();
            self.run(now, cause.arrived, self.cause.repaint);
        }
        let trim_at = match ran {
            true => self.trim_deadline(now),
            false => deadlines.trim,
        };
        let trim = requested || due(trim_at, now);
        if trim {
            self.trim(now);
        }
        match held {
            Some(not_before) => Status::Waiting(Wake::At(not_before)),
            None if urgent || trim || self.startup_step() => Status::Ran,
            None => {
                let wake = deadlines.wake();
                assert!(
                    !matches!(wake, Wake::At(at) if at <= now),
                    "invariant: window {} handles a passed deadline in the turn it passes: {deadlines:?} at {now:?}",
                    self.id
                );
                Status::Waiting(wake)
            }
        }
    }

    fn maintain(&mut self) -> bool {
        let Stage::Running(target) = &mut self.stage else {
            return false;
        };
        let changed = target.maintenance();
        if changed {
            target.invalidate();
        }
        changed
    }

    fn run(&mut self, started: WallInstant, arrived: bool, repaint: bool) {
        crate::profile::begin_traced_frame(crate::profile::Role::Render, self.id);
        self.stats.waits.fetch_add(1, Ordering::Relaxed);
        self.stats.picked_ns.store(epoch_ns(), Ordering::Relaxed);
        self.stats
            .service_thread
            .store(thread_token(), Ordering::Relaxed);
        if self.start() {
            let hidden = self.stats.hidden.load(Ordering::Acquire);
            if let Stage::Running(target) = &mut self.stage
                && hidden != self.hidden_seen
            {
                target.visibility(hidden);
            }
            self.hidden_seen = hidden;
        }
        self.stats.waited_ns.store(epoch_ns(), Ordering::Relaxed);
        let mut commands = std::mem::take(&mut self.inbox);
        drain(&mut self.commands, &mut commands);
        let (mut scenes, next_frame) = self.advance(commands);
        let sized = self.side.viewport().is_some();
        let forced = next_frame.is_none() && (arrived || repaint) && sized;
        let frame = match (next_frame.filter(|_| sized), forced) {
            (Some(frame), _) => {
                self.last_frame = frame;
                Some(frame)
            }
            (None, true) => Some(self.last_frame),
            (None, false) => None,
        };
        self.presented_last = false;
        let mut announced = false;
        if let Some(frame) = frame {
            if forced {
                self.stats.forced.fetch_add(1, Ordering::Relaxed);
            }
            let silent = forced && !arrived && repaint && self.quiet;
            let execution = self.execute(frame, arrived || (forced && !silent));
            scenes += execution.scenes;
            let feedback = execution.feedback;
            let silent = silent && !execution.late_commands;
            let presented = feedback
                .iter()
                .any(|item| matches!(item, Feedback::Presented(_)));
            #[cfg(feature = "tracy")]
            if presented {
                crate::profile::framed();
            }
            self.presented_last = presented;
            self.unshown = !presented;
            let feedback = match silent {
                true => feedback
                    .into_iter()
                    .filter(|item| !matches!(item, Feedback::Presented(_)))
                    .collect(),
                false => feedback,
            };
            self.settle_pending(started);
            if self.presented_last {
                crate::debug::presented(self.id);
                self.stats.presented_ns.store(epoch_ns(), Ordering::Relaxed);
                self.stats.scenes_presented.store(
                    self.stats.scenes_applied.load(Ordering::Relaxed),
                    Ordering::Release,
                );
            }
            announced = self.announce(feedback);
        }
        if scenes > 0 && !announced {
            let _ = self.events.send(RenderEvent::Skipped);
        }
        crate::profile::note(|| {
            format!(
                "render_cause=arrived:{arrived},forced:{forced},repaint:{repaint},presented:{}",
                self.presented_last
            )
        });
        self.record(super::runs::RunCause {
            forced,
            framed: frame.is_some(),
            presented: self.presented_last,
            ..self.cause
        });
        crate::profile::end_traced_frame(crate::profile::Role::Render, self.id);
        self.not_before = match (self.paced, self.presented_last, self.wake, self.pending) {
            (false, true, ..) | (false, false, RenderWake::Idle, Pending::Settled) => None,
            _ => Some(started + self.interval),
        };
    }

    fn record(&self, cause: super::runs::RunCause) {
        super::runs::record(
            cause,
            [
                self.stats.full_frames.load(Ordering::Relaxed),
                self.stats.partial_frames.load(Ordering::Relaxed),
                self.stats.culled_commands.load(Ordering::Relaxed),
            ],
        );
    }

    fn settle_pending(&mut self, now: WallInstant) {
        let (repaint, interval) = match &self.stage {
            Stage::Running(target) => (target.repaint(), target.animation_interval(self.interval)),
            _ => (Repaint::Settled, self.interval),
        };
        self.pending = match repaint {
            Repaint::Settled => {
                self.quiet = false;
                self.polls = 0;
                Pending::Settled
            }
            Repaint::NextFrame => {
                self.quiet = false;
                Pending::Continuous
            }
            Repaint::Animating => {
                self.quiet = true;
                Pending::At(now + interval)
            }
            Repaint::Heavy => {
                self.quiet = true;
                let delay = interval.max(Duration::from_nanos(33_333_333));
                #[cfg(target_arch = "wasm32")]
                let delay = delay.saturating_sub(self.interval / 4);
                Pending::At(now + delay)
            }
            Repaint::Still(rest) => {
                self.quiet = true;
                self.polls = 0;
                Pending::At(now + rest)
            }
            Repaint::Poll(delay) => match self.polls < MAX_PENDING_POLLS {
                true => {
                    self.polls += 1;
                    Pending::At(now + delay)
                }
                false => Pending::Settled,
            },
        };
    }

    fn advance(&mut self, commands: Vec<RenderCommand>) -> (u64, Option<FrameId>) {
        let scenes = commands
            .iter()
            .filter(|command| matches!(command, RenderCommand::Scene(_)))
            .count() as u64;
        self.stats
            .scenes_applied
            .fetch_add(scenes, Ordering::Relaxed);
        if !commands.is_empty() {
            self.polls = 0;
        }
        self.seen_arrivals = self.stats.arrivals.load(Ordering::Acquire);
        let input = RenderInput {
            commands,
            feedback: Vec::new(),
            present_at: self.present_time(),
        };
        let step_span = aqua_protocol::probe::span(aqua_protocol::probe::Phase::Input);
        let output = self.side.step(input);
        drop(step_span);
        self.stats.stepped_ns.store(epoch_ns(), Ordering::Relaxed);
        self.wake = output.wake;
        for event in output.events {
            if self.events.send(event).is_err() {
                break;
            }
        }
        (scenes, output.frame)
    }

    fn execute(&mut self, mut frame: FrameId, invalidate: bool) -> Execution {
        let live = self.start();
        let mut scenes = 0;
        let mut late_commands = false;
        if let (Stage::Running(target), true) = (&mut self.stage, live) {
            {
                let _span = aqua_protocol::probe::span(aqua_protocol::probe::Phase::Wait);
                target.wait_frame();
            }
            let mut commands = Vec::new();
            drain(&mut self.commands, &mut commands);
            if !commands.is_empty() {
                late_commands = true;
                self.stats.picked_ns.store(epoch_ns(), Ordering::Relaxed);
                let (added, next_frame) = self.advance(commands);
                scenes = added;
                if let Some(next_frame) = next_frame {
                    frame = next_frame;
                    self.last_frame = frame;
                }
            }
            self.stats.waited_ns.store(epoch_ns(), Ordering::Relaxed);
        }
        let feedback = match (&mut self.stage, live) {
            (Stage::Running(target), true) => {
                if invalidate {
                    target.invalidate();
                }
                let feedback = target.present(&mut self.side, frame);
                for diagnostic in target.diagnostics() {
                    if self
                        .events
                        .send(RenderEvent::Diagnostic(diagnostic))
                        .is_err()
                    {
                        break;
                    }
                }
                feedback
            }
            (Stage::Dead { reported }, _) => match std::mem::replace(reported, true) {
                true => Vec::new(),
                false => vec![Feedback::DeviceLost],
            },
            _ => Vec::new(),
        };
        Execution {
            feedback,
            scenes,
            late_commands,
        }
    }

    fn finish(self) -> RenderSide {
        let Self { side, stage, .. } = self;
        drop(stage);
        side
    }
}

fn apply_controls(shared: &Shared, slots: &mut Vec<Slot>) -> bool {
    let mut shutdown = false;
    let controls: Vec<Control> = locked(&shared.control).drain(..).collect();
    for control in controls {
        match control {
            Control::Add(id, new) => slots.push(Slot::new(id, *new)),
            Control::Remove(id, reply) => {
                let removed = slots
                    .iter()
                    .position(|slot| slot.id == id)
                    .map(|index| slots.remove(index).finish());
                if let Err(error) = reply.send(removed) {
                    eprintln!("aqua: render slot {id} removal receiver closed: {error}");
                }
            }
            Control::Shutdown => shutdown = true,
        }
    }
    shutdown
}

fn tick_slots(slots: &mut Vec<Slot>, now: WallInstant) -> Wake {
    let mut next = Wake::OnEvent;
    slots.retain_mut(|slot| match slot.tick(now) {
        Status::Closed => false,
        Status::Ran => {
            #[cfg(target_arch = "wasm32")]
            let wake = slot.deadlines(WallInstant::now(), false).wake();
            #[cfg(not(target_arch = "wasm32"))]
            let wake = Wake::At(now);
            next = next.or_sooner(wake);
            true
        }
        Status::Waiting(wake) => {
            next = next.or_sooner(wake);
            true
        }
    });
    next
}
