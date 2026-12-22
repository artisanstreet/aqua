use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant as WallInstant};

use aqua::render::host::{FrameTarget, GpuFrames, RenderStats, TargetInit};
use aqua::render::link::{ExternalUpdate, InitFactory, RenderLink};
use aqua::render::lower::Lowering;
use aqua::render::service::{NewSlot, RenderLoop, RenderService, ServiceHandle, Turn, Wake};
use aqua_core::vector::VectorSource;
use aqua_core::{DisplayItem, Oklch, Rect, Size};
use aqua_gpu_ref::RefBackend;
use aqua_graph::{Extent, FramePlan};
use aqua_protocol::{
    Feedback, FrameId, FrameInputs, FrameReport, GpuBackend, GpuCapabilities, GpuError,
    GpuReadback, Instant, PresentHint, PresentTimes, RecoveryReport, RenderCommand, RenderEvent,
    SurfaceId, SurfaceTarget, UploadBatch,
};
use aqua_runtime::{emit_scene_diff, RenderSide};
use aqua_scene::Scene;
use aqua_text::{SharedFonts, SharedRuns};
use aqua_transport::{
    channel, Receiver, Sender, SharedClock, IDLE_TRIM_AFTER, VISIBLE_IDLE_TRIM_AFTER,
};

const EXTENT: Extent = Extent {
    width: 32,
    height: 32,
};
const BOUNDS: Rect = Rect {
    x: 0.0,
    y: 0.0,
    w: 32.0,
    h: 32.0,
};
const INTERVAL: Duration = Duration::from_millis(4);
const RETRY: Duration = Duration::from_millis(8);
const REPAIR: Duration = Duration::from_nanos(16_666_667);
const OUTAGE: Duration = Duration::from_secs(3600);
const EVENT_LIMIT: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Screen {
    covered: AtomicBool,
    starved: AtomicBool,
    owed: AtomicBool,
    lost: AtomicBool,
    reset: AtomicBool,
    frames_fail: AtomicBool,
    uploads_fail: AtomicBool,
    attempts: AtomicU32,
    recoveries: AtomicU32,
    presents: AtomicU32,
    maintained: AtomicU32,
    shown: Mutex<Option<[u8; 4]>>,
}

impl Screen {
    fn attempts(&self) -> u32 {
        self.attempts.load(Ordering::Acquire)
    }

    fn recoveries(&self) -> u32 {
        self.recoveries.load(Ordering::Acquire)
    }

    fn presents(&self) -> u32 {
        self.presents.load(Ordering::Acquire)
    }

    fn maintained(&self) -> u32 {
        self.maintained.load(Ordering::Acquire)
    }

    fn shown(&self) -> Option<[u8; 4]> {
        *self.shown.lock().unwrap()
    }

    fn unavailable(&self) -> bool {
        self.covered.load(Ordering::Acquire) || self.starved.load(Ordering::Acquire)
    }

    fn owed_frame_in(&self) -> Option<Duration> {
        self.owed
            .load(Ordering::Acquire)
            .then_some(match self.unavailable() {
                true => RETRY,
                false => Duration::ZERO,
            })
    }
}

struct Window {
    inner: RefBackend,
    capabilities: GpuCapabilities,
    screen: Arc<Screen>,
}

impl Window {
    fn new(inner: RefBackend, screen: Arc<Screen>) -> Self {
        let mut capabilities = inner.capabilities().clone();
        capabilities.features.window_surfaces = true;
        Self {
            inner,
            capabilities,
            screen,
        }
    }
}

impl GpuBackend for Window {
    type Error = GpuError;

    fn capabilities(&self) -> &GpuCapabilities {
        &self.capabilities
    }

    fn create_surface(&mut self, target: SurfaceTarget) -> Result<SurfaceId, GpuError> {
        self.inner.create_surface(target)
    }

    fn upload(&mut self, batch: UploadBatch) -> Result<(), GpuError> {
        match self.screen.uploads_fail.load(Ordering::Acquire) {
            true => Err(GpuError::DeviceFailure("injected upload loss".into())),
            false => self.inner.upload(batch),
        }
    }

    fn execute(&mut self, plan: &FramePlan, inputs: &FrameInputs) -> Result<FrameReport, GpuError> {
        match (
            self.screen.lost.load(Ordering::Acquire)
                || self.screen.reset.swap(false, Ordering::AcqRel),
            self.screen.frames_fail.load(Ordering::Acquire),
        ) {
            (true, _) => Err(GpuError::DeviceFailure("injected loss".into())),
            (false, true) => Err(GpuError::Unsupported("injected frame failure")),
            (false, false) => self.inner.execute(plan, inputs),
        }
    }

    fn present(&mut self, surface: SurfaceId, hint: PresentHint) -> Result<PresentTimes, GpuError> {
        self.screen.presents.fetch_add(1, Ordering::AcqRel);
        self.screen.owed.store(false, Ordering::Release);
        let pixels = self.inner.read_surface(surface)?;
        *self.screen.shown.lock().unwrap() = pixels.rgba8.first_chunk().copied();
        self.inner.present(surface, hint)
    }

    fn recover(&mut self) -> Result<RecoveryReport, GpuError> {
        self.screen.recoveries.fetch_add(1, Ordering::AcqRel);
        match self.screen.lost.load(Ordering::Acquire) {
            true => Err(GpuError::DeviceFailure("no adapter is left".into())),
            false => self.inner.recover(),
        }
    }

    fn resize_surface(&mut self, surface: SurfaceId, extent: Extent) -> Result<(), GpuError> {
        self.inner.resize_surface(surface, extent)
    }

    fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), GpuError> {
        self.inner.destroy_surface(surface)
    }

    fn defer_unavailable_frame(&mut self, _surface: SurfaceId) -> bool {
        self.screen.attempts.fetch_add(1, Ordering::AcqRel);
        let unavailable = self.screen.unavailable();
        self.screen.owed.fetch_or(unavailable, Ordering::AcqRel);
        unavailable
    }
}

fn target(
    screen: Arc<Screen>,
    clock: SharedClock,
    externals: std::sync::mpsc::Receiver<ExternalUpdate>,
    stats: Arc<RenderStats>,
) -> TargetInit {
    Box::new(move || {
        let mut inner = RefBackend::new();
        let surface = inner
            .create_surface(SurfaceTarget::Offscreen(EXTENT))
            .map_err(|error| error.to_string())?;
        let maintained = screen.clone();
        let frames = GpuFrames::with_clock(
            Window::new(inner, screen),
            surface,
            EXTENT,
            Lowering::new(SharedFonts::new_lazy(), SharedRuns::new()),
            externals,
            stats,
            clock,
        )
        .with_owed_frames(|window, _| window.screen.owed_frame_in())
        .with_maintenance(move |_| {
            maintained.maintained.fetch_add(1, Ordering::AcqRel);
        });
        Ok(Box::new(frames) as Box<dyn FrameTarget>)
    })
}

fn filled(color: &str) -> Scene {
    let mut scene = Scene::new();
    scene.insert(DisplayItem::Rect {
        bounds: BOUNDS,
        radius: 0.0,
        fill: Oklch::from_hex(color).unwrap(),
        border_width: 0.0,
        border_color: Oklch::TRANSPARENT,
        shadow: None,
    });
    scene
}

fn drawing() -> Scene {
    let mut scene = Scene::new();
    scene.insert(DisplayItem::Vector {
        bounds: BOUNDS,
        source: VectorSource::svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><path d="M 0 0 H 32 V 32 H 0 Z" fill="white"/></svg>"#,
        ),
        opacity: 1.0,
    });
    scene
}

fn opening(mut scene: Scene) -> Vec<RenderCommand> {
    vec![
        RenderCommand::Viewport {
            size: Size::new(32.0, 32.0),
            scale: 1.0,
        },
        RenderCommand::Scene(emit_scene_diff(&mut scene)),
    ]
}

struct Desk {
    turns: RenderLoop,
    _service: ServiceHandle,
    _externals: std::sync::mpsc::Sender<ExternalUpdate>,
    commands: Sender<Vec<RenderCommand>>,
    events: Receiver<RenderEvent>,
    screen: Arc<Screen>,
    stats: Arc<RenderStats>,
    clock: SharedClock,
    now: WallInstant,
}

impl Desk {
    fn open(scene: Scene) -> Self {
        let turns = RenderLoop::default();
        let service = turns.handle();
        let (externals, receiver) = std::sync::mpsc::channel();
        let (commands, inbox) = channel(16);
        let (outbox, events) = channel(16);
        let screen = Arc::new(Screen::default());
        let stats = Arc::new(RenderStats::default());
        let clock = SharedClock::default();
        service.add(NewSlot {
            commands: inbox,
            events: outbox,
            init: target(screen.clone(), clock.clone(), receiver, stats.clone()),
            clock: Arc::new(|| Instant::ZERO),
            interval: INTERVAL,
            stats: stats.clone(),
        });
        let mut desk = Self {
            turns,
            _service: service,
            _externals: externals,
            commands,
            events,
            screen,
            stats,
            clock,
            now: WallInstant::now(),
        };
        desk.commands.try_send(opening(scene)).unwrap();
        assert_eq!(desk.settle(), Wake::At(desk.now + VISIBLE_IDLE_TRIM_AFTER));
        assert_eq!(desk.screen.presents(), 1);
        assert!(matches!(desk.answers()[..], [RenderEvent::Presented(_)]));
        desk
    }

    fn turn(&mut self) -> Wake {
        match self.turns.turn(self.now) {
            Turn::Wait(wake) => wake,
            Turn::Shutdown => panic!("nothing shut the render loop down"),
        }
    }

    fn settle(&mut self) -> Wake {
        let now = self.now;
        (0..8)
            .map(|_| self.turn())
            .find(|wake| !matches!(wake, Wake::At(at) if *at <= now))
            .expect("the render loop goes to sleep")
    }

    fn advance(&mut self, by: Duration) {
        self.now += by;
        self.clock.advance(by);
    }

    fn pass(&mut self, time: Duration) -> Wake {
        let end = self.now + time;
        loop {
            let wake = self.settle();
            self.answers();
            match wake {
                Wake::At(at) if at <= end => self.advance(at - self.now),
                wake => {
                    self.advance(end - self.now);
                    return wake;
                }
            }
        }
    }

    fn cover(&self, covered: bool) {
        self.screen.covered.store(covered, Ordering::Release);
        self.stats.hidden.store(covered, Ordering::Release);
    }

    fn show(&mut self, color: &str) {
        let diff = emit_scene_diff(&mut filled(color));
        self.commands
            .try_send(vec![RenderCommand::Scene(diff)])
            .unwrap();
    }

    fn answers(&mut self) -> Vec<RenderEvent> {
        self.events.drain(16)
    }

    fn trims(&self) -> u64 {
        self.stats.trims.load(Ordering::Acquire)
    }
}

#[test]
fn a_covered_window_trims_once_and_then_only_an_event_wakes_it() {
    let mut desk = Desk::open(filled("#336699"));
    desk.cover(true);
    assert_eq!(desk.settle(), Wake::At(desk.now + IDLE_TRIM_AFTER));
    assert_eq!(desk.trims(), 0);

    desk.advance(IDLE_TRIM_AFTER);
    assert_eq!(desk.settle(), Wake::OnEvent);
    assert_eq!((desk.trims(), desk.screen.maintained()), (1, 1));

    let attempts = desk.screen.attempts();
    desk.advance(Duration::from_secs(3600));
    assert_eq!(desk.turn(), Wake::OnEvent);
    assert_eq!(desk.screen.attempts(), attempts);

    desk.show("#ff0000");
    assert_eq!(desk.settle(), Wake::OnEvent);
    assert_eq!(desk.screen.attempts(), attempts + 1);
    assert_eq!(desk.answers(), [RenderEvent::Skipped]);
    assert_eq!((desk.trims(), desk.screen.maintained()), (1, 1));
    assert_eq!(desk.screen.presents(), 1);
}

#[test]
fn uncovering_a_window_presents_the_scene_it_could_not_show_in_the_same_turn() {
    let mut desk = Desk::open(filled("#336699"));
    desk.cover(true);
    desk.show("#ff0000");
    desk.settle();
    desk.advance(IDLE_TRIM_AFTER);
    assert_eq!(desk.settle(), Wake::OnEvent);
    desk.answers();

    desk.cover(false);
    desk.turn();
    assert_eq!(desk.screen.presents(), 2);
    assert_eq!(desk.screen.shown(), Some([255, 0, 0, 255]));
    assert!(matches!(desk.answers()[..], [RenderEvent::Presented(_)]));
    assert_eq!(desk.settle(), Wake::At(desk.now + VISIBLE_IDLE_TRIM_AFTER));
}

#[test]
fn a_visible_window_trims_without_drawing_another_frame() {
    let mut desk = Desk::open(filled("#336699"));
    desk.advance(VISIBLE_IDLE_TRIM_AFTER);
    assert_eq!(desk.settle(), Wake::OnEvent);
    assert_eq!((desk.trims(), desk.screen.presents()), (1, 1));
    desk.show("#ff0000");
    assert_eq!(desk.settle(), Wake::At(desk.now + VISIBLE_IDLE_TRIM_AFTER));
    assert_eq!(desk.screen.shown(), Some([255, 0, 0, 255]));
}

#[test]
fn a_frame_shown_at_the_idle_deadline_keeps_its_glyphs_and_moves_the_deadline() {
    let mut desk = Desk::open(filled("#336699"));
    desk.advance(VISIBLE_IDLE_TRIM_AFTER);
    desk.show("#ff0000");
    assert_eq!(desk.settle(), Wake::At(desk.now + VISIBLE_IDLE_TRIM_AFTER));
    assert_eq!((desk.trims(), desk.screen.presents()), (0, 2));
}

#[test]
fn a_window_whose_frames_fail_still_trims_once() {
    let mut desk = Desk::open(filled("#336699"));
    desk.screen.frames_fail.store(true, Ordering::Release);
    desk.advance(VISIBLE_IDLE_TRIM_AFTER);
    desk.show("#ff0000");
    assert_eq!(desk.settle(), Wake::At(desk.now + REPAIR));
    assert_eq!((desk.trims(), desk.screen.presents()), (1, 1));
    desk.pass(OUTAGE);
    assert_eq!((desk.trims(), desk.screen.presents()), (1, 1));
}

#[test]
fn a_visible_window_that_lost_its_device_shows_the_missed_scene_without_an_event() {
    let mut desk = Desk::open(filled("#336699"));
    desk.screen.reset.store(true, Ordering::Release);
    desk.show("#ff0000");
    assert_eq!(desk.settle(), Wake::At(desk.now + REPAIR));
    assert_eq!(
        desk.answers(),
        [RenderEvent::DeviceLost, RenderEvent::Skipped]
    );

    desk.advance(REPAIR);
    assert_eq!(desk.settle(), Wake::At(desk.now + VISIBLE_IDLE_TRIM_AFTER));
    assert!(matches!(
        desk.answers()[..],
        [RenderEvent::DeviceRecovered, RenderEvent::Presented(_)]
    ));
    assert_eq!(desk.screen.shown(), Some([255, 0, 0, 255]));
    assert_eq!(desk.screen.recoveries(), 1);

    desk.advance(VISIBLE_IDLE_TRIM_AFTER);
    assert_eq!(desk.settle(), Wake::OnEvent);
}

#[test]
fn a_long_device_outage_is_probed_ever_less_often_and_ends_with_the_latest_scene_on_screen() {
    let mut desk = Desk::open(filled("#336699"));
    desk.screen.lost.store(true, Ordering::Release);
    desk.show("#ff0000");
    desk.pass(OUTAGE);
    let recoveries = desk.screen.recoveries();
    assert!((10..=20).contains(&recoveries), "{recoveries}");
    desk.pass(OUTAGE);
    assert!(desk.screen.recoveries() <= recoveries + 1);
    assert_eq!(desk.screen.presents(), 1);

    desk.screen.lost.store(false, Ordering::Release);
    assert_eq!(desk.pass(OUTAGE * 4), Wake::OnEvent);
    assert_eq!(desk.screen.shown(), Some([255, 0, 0, 255]));
    assert_eq!(desk.screen.presents(), 2);
}

#[test]
fn a_covered_window_does_not_probe_a_lost_device_and_starts_over_when_uncovered() {
    let mut desk = Desk::open(filled("#336699"));
    desk.screen.lost.store(true, Ordering::Release);
    desk.show("#ff0000");
    desk.pass(OUTAGE);
    desk.stats.hidden.store(true, Ordering::Release);
    assert_eq!(desk.settle(), Wake::OnEvent);

    desk.stats.hidden.store(false, Ordering::Release);
    assert_eq!(desk.settle(), Wake::At(desk.now + REPAIR));
    desk.screen.lost.store(false, Ordering::Release);
    desk.advance(REPAIR);
    desk.settle();
    assert_eq!(desk.screen.shown(), Some([255, 0, 0, 255]));
}

#[test]
fn a_trim_that_loses_the_device_reports_it_once_and_then_redraws_the_window() {
    let mut desk = Desk::open(drawing());
    desk.screen.uploads_fail.store(true, Ordering::Release);
    desk.advance(VISIBLE_IDLE_TRIM_AFTER);
    assert_eq!(desk.settle(), Wake::At(desk.now + REPAIR));
    assert_eq!(desk.answers(), [RenderEvent::DeviceLost]);
    assert_eq!(desk.trims(), 1);

    desk.screen.uploads_fail.store(false, Ordering::Release);
    desk.advance(REPAIR);
    assert_eq!(desk.settle(), Wake::At(desk.now + VISIBLE_IDLE_TRIM_AFTER));
    assert!(matches!(
        desk.answers()[..],
        [RenderEvent::DeviceRecovered, RenderEvent::Presented(_)]
    ));
    assert_eq!(desk.screen.presents(), 2);
}

fn owing() -> Desk {
    let mut desk = Desk::open(filled("#336699"));
    desk.screen.starved.store(true, Ordering::Release);
    desk.show("#ff0000");
    assert_eq!(desk.settle(), Wake::At(desk.now + RETRY));
    assert_eq!(desk.answers(), [RenderEvent::Skipped]);
    desk.advance(RETRY);
    desk.screen.starved.store(false, Ordering::Release);
    desk
}

#[test]
fn a_frame_owed_to_the_screen_is_shown_once_a_drawable_returns() {
    let mut desk = owing();
    assert_eq!(desk.settle(), Wake::At(desk.now + VISIBLE_IDLE_TRIM_AFTER));
    assert_eq!(desk.screen.presents(), 2);
    assert_eq!(desk.screen.shown(), Some([255, 0, 0, 255]));
}

#[test]
fn an_owed_frame_that_fails_rests_before_the_next_try_and_is_drawn_by_the_next_scene() {
    let mut desk = owing();
    let attempts = desk.screen.attempts();
    desk.screen.frames_fail.store(true, Ordering::Release);
    assert_eq!(desk.settle(), Wake::At(desk.now + REPAIR));
    assert_eq!(desk.screen.attempts(), attempts + 1);

    desk.screen.frames_fail.store(false, Ordering::Release);
    desk.show("#00ff00");
    assert_eq!(desk.settle(), Wake::At(desk.now + VISIBLE_IDLE_TRIM_AFTER));
    assert_eq!(desk.screen.shown(), Some([0, 255, 0, 255]));
}

#[test]
fn an_owed_frame_on_a_lost_device_reports_each_failed_attempt_once() {
    let mut desk = owing();
    let repair = Wake::At(desk.now + REPAIR);
    desk.screen.lost.store(true, Ordering::Release);
    assert_eq!(desk.settle(), repair);
    assert_eq!(desk.answers(), [RenderEvent::DeviceLost]);

    desk.show("#00ff00");
    assert_eq!(desk.settle(), repair);
    assert_eq!(
        desk.answers(),
        [RenderEvent::DeviceLost, RenderEvent::Skipped]
    );

    desk.screen.lost.store(false, Ordering::Release);
    desk.show("#0000ff");
    desk.settle();
    assert!(matches!(
        desk.answers()[..],
        [RenderEvent::DeviceRecovered, RenderEvent::Presented(_)]
    ));
    assert_eq!(desk.screen.shown(), Some([0, 0, 255, 255]));
}

#[derive(Default)]
struct Uncovering {
    trim_readings: Mutex<VecDeque<Duration>>,
    trims: AtomicU32,
}

struct UncoveringTarget(Arc<Uncovering>);

impl FrameTarget for UncoveringTarget {
    fn wait_frame(&mut self) {}

    fn present(&mut self, _side: &mut RenderSide, frame: FrameId) -> Vec<Feedback> {
        vec![Feedback::Presented(frame)]
    }

    fn trim_in(&mut self) -> Option<Duration> {
        self.0.trim_readings.lock().unwrap().pop_front()
    }

    fn trim(&mut self) -> Vec<Feedback> {
        self.0.trims.fetch_add(1, Ordering::AcqRel);
        Vec::new()
    }
}

#[test]
fn a_window_uncovered_while_its_trim_falls_due_keeps_the_render_thread_running() {
    let window = Arc::new(Uncovering::default());
    let mut turns = RenderLoop::default();
    let (mut commands, inbox) = channel(16);
    let (outbox, _events) = channel(16);
    let target = UncoveringTarget(window.clone());
    turns.handle().add(NewSlot {
        commands: inbox,
        events: outbox,
        init: Box::new(move || Ok(Box::new(target) as Box<dyn FrameTarget>)),
        clock: Arc::new(|| Instant::ZERO),
        interval: INTERVAL,
        stats: Arc::new(RenderStats::default()),
    });
    let mut now = WallInstant::now();
    commands.try_send(opening(filled("#336699"))).unwrap();
    for _ in 0..4 {
        turns.turn(now);
        now += INTERVAL;
    }

    let left = VISIBLE_IDLE_TRIM_AFTER - IDLE_TRIM_AFTER;
    window
        .trim_readings
        .lock()
        .unwrap()
        .extend([Duration::ZERO, left, left]);
    turns.turn(now);
    assert_eq!(window.trims.load(Ordering::Acquire), 1);
    assert_eq!(turns.turn(now), Turn::Wait(Wake::At(now + left)));
}

fn next_answer(link: &mut RenderLink) -> RenderEvent {
    let deadline = WallInstant::now() + EVENT_LIMIT;
    loop {
        let left = deadline.saturating_duration_since(WallInstant::now());
        let event = link.wait_event(left).expect("the render thread answers");
        if matches!(event, RenderEvent::Presented(_) | RenderEvent::Skipped) {
            return event;
        }
    }
}

#[test]
fn the_render_thread_trims_a_covered_window_once_and_shows_its_last_scene_when_uncovered() {
    let screen = Arc::new(Screen::default());
    let clock = SharedClock::default();
    let service = RenderService::new().unwrap();
    let window: InitFactory = {
        let (screen, clock) = (screen.clone(), clock.clone());
        Box::new(move |context| target(screen, clock, context.externals, context.stats))
    };
    let mut link = RenderLink::spawn(
        &service,
        window,
        Arc::new(|_| {}),
        Arc::new(|| Instant::ZERO),
        INTERVAL,
        Arc::new(|| {}),
    );
    link.push_commands(opening(filled("#336699")));
    assert!(matches!(next_answer(&mut link), RenderEvent::Presented(_)));

    screen.covered.store(true, Ordering::Release);
    clock.advance(IDLE_TRIM_AFTER);
    link.set_hidden(true);
    for color in ["#00ff00", "#0000ff", "#ff0000"] {
        link.push_scene(&mut filled(color));
        assert_eq!(next_answer(&mut link), RenderEvent::Skipped);
    }
    assert_eq!(link.stats().trims.load(Ordering::Acquire), 1);
    assert_eq!(screen.maintained(), 1);

    screen.covered.store(false, Ordering::Release);
    link.set_hidden(false);
    assert!(matches!(next_answer(&mut link), RenderEvent::Presented(_)));
    assert_eq!(screen.presents(), 2);
    assert_eq!(screen.shown(), Some([255, 0, 0, 255]));
}
