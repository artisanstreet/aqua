use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Duration;
use web_time::Instant as WallInstant;

use aqua_core::{Rect, Size};
use aqua_graph::Extent;
use aqua_protocol::{
    Feedback, FrameId, GpuBackend, GpuError, Instant, PresentHint, RenderDiagnostic, SurfaceId,
};
use aqua_runtime::RenderSide;
use aqua_text::SharedRuns;
use aqua_transport::{
    Clock as HostClock, GpuRenderHost, HostConfig, HostCounters, Inspector, MonotonicClock,
    RenderHost,
};

use super::damage::{DamagePlanner, LastLowering, Plan};
use super::link::ExternalUpdate;
use super::lower::Lowering;

const FRAME_INTERVAL: Duration = Duration::from_nanos(16_666_667);
const MAINTENANCE_FRAMES: u64 = 900;
const MEMORY_PLOT_INTERVAL: Duration = Duration::from_secs(1);
const PENDING_POLL: Duration = Duration::from_millis(33);
const HEAVY_REPAINT_RATIO: f32 = 0.2;

pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repaint {
    #[default]
    Settled,
    NextFrame,
    Animating,
    Heavy,
    Still(Duration),
    Poll(Duration),
}

impl Repaint {
    pub fn from_report(
        report: &super::lower::LowerReport,
        transition: bool,
        repaint_ratio: f32,
    ) -> Self {
        let shader_only = report.shader_animation
            && !report.pulsing
            && !report.spinning
            && !report.shimmering
            && !report.shape_animation;
        let still = report
            .still_micros
            .filter(|_| !report.animated())
            .map(Duration::from_micros);
        match (
            report.animated() || report.shimmering,
            transition,
            report.visible_pending > 0,
            still,
        ) {
            (true, true, _, _) => Repaint::NextFrame,
            (true, false, true, Some(rest)) => Repaint::Poll(rest.min(PENDING_POLL)),
            (true, false, false, Some(rest)) => Repaint::Still(rest),
            (true, false, _, None) if report.shape_animation => Repaint::Animating,
            (true, false, _, None) if shader_only => {
                Repaint::Still(Duration::from_nanos(33_333_333))
            }
            (true, false, _, None) => match repaint_ratio > HEAVY_REPAINT_RATIO {
                true => Repaint::Heavy,
                false => Repaint::Animating,
            },
            (false, _, true, _) => Repaint::Poll(PENDING_POLL),
            (false, _, false, _) => Repaint::Settled,
        }
    }
}

pub type DamageSlot = Rc<RefCell<Option<Vec<Rect>>>>;

pub trait FrameTarget {
    fn paced(&self) -> bool {
        false
    }
    fn animation_interval(&self, fallback: Duration) -> Duration {
        fallback
    }
    fn wait_frame(&mut self);
    fn present(&mut self, side: &mut RenderSide, frame: FrameId) -> Vec<Feedback>;
    fn diagnostics(&mut self) -> Vec<RenderDiagnostic> {
        Vec::new()
    }
    fn invalidate(&mut self) {}
    fn startup_pending(&self) -> bool {
        false
    }
    fn startup_step(&mut self) {}
    fn maintenance_in(&mut self) -> Option<Duration> {
        None
    }
    fn maintenance(&mut self) -> bool {
        false
    }
    fn trim_in(&mut self) -> Option<Duration> {
        None
    }
    fn trim(&mut self) -> Vec<Feedback> {
        Vec::new()
    }
    fn visibility(&mut self, _hidden: bool) {}
    fn repaint(&self) -> Repaint {
        Repaint::Settled
    }
}

#[derive(Debug, Default)]
pub struct RenderStats {
    pub frames: AtomicU64,
    pub lower_ns: AtomicU64,
    pub lower_max_ns: AtomicU64,
    pub execute_ns: AtomicU64,
    pub execute_max_ns: AtomicU64,
    pub present_ns: AtomicU64,
    pub recoveries: AtomicU64,
    pub failures: AtomicU64,
    pub skipped_items: AtomicU64,
    pub commands: AtomicU64,
    pub glyphs: AtomicU64,
    pub immediate: std::sync::atomic::AtomicBool,
    pub glide: std::sync::atomic::AtomicBool,
    pub trim: std::sync::atomic::AtomicBool,
    pub gpu_ns: AtomicU64,
    pub waits: AtomicU64,
    pub arrivals: AtomicU64,
    pub forced: AtomicU64,
    pub culled_commands: AtomicU64,
    pub partial_frames: AtomicU64,
    pub full_frames: AtomicU64,
    pub damaged_pixels: AtomicU64,
    pub trims: AtomicU64,
    pub attached: AtomicU64,
    pub service_thread: AtomicU64,
    pub device_sharers: AtomicU64,
    pub inject_loss: std::sync::atomic::AtomicBool,
    pub hidden: std::sync::atomic::AtomicBool,
    pub atlas_mask_bytes: AtomicU64,
    pub atlas_color_bytes: AtomicU64,
    pub atlas_pages: AtomicU64,
    pub slug_bytes: AtomicU64,
    pub atlas_created: AtomicU64,
    pub atlas_upload_bytes: AtomicU64,
    pub glyph_rasterized: AtomicU64,
    pub slug_created: AtomicU64,
    pub slug_upload_bytes: AtomicU64,
    pub scenes_applied: AtomicU64,
    pub scenes_presented: AtomicU64,
    pub picked_ns: AtomicU64,
    pub waited_ns: AtomicU64,
    pub stepped_ns: AtomicU64,
    pub presented_ns: AtomicU64,
}

pub fn epoch_ns() -> u64 {
    static EPOCH: std::sync::OnceLock<WallInstant> = std::sync::OnceLock::new();
    let nanos = EPOCH.get_or_init(WallInstant::now).elapsed().as_nanos();
    u64::try_from(nanos).unwrap_or(u64::MAX)
}

impl RenderStats {
    fn add(counter: &AtomicU64, max: Option<&AtomicU64>, elapsed: Duration) {
        let nanos = u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX);
        counter.fetch_add(nanos, Ordering::Relaxed);
        if let Some(max) = max {
            max.fetch_max(nanos, Ordering::Relaxed);
        }
    }
}

type RepaintProbe<B> = Box<dyn Fn(&B, SurfaceId, &[Rect]) -> Option<Rect>>;
type Maintenance<B> = Box<dyn FnMut(&mut B)>;
type Release<B> = Box<dyn FnMut(&mut B)>;
type Pressure<B> = Box<dyn FnMut(&mut B) -> bool>;
type OwedFrame<B> = Box<dyn Fn(&B, SurfaceId) -> Option<Duration>>;
type Visibility<B> = Box<dyn FnMut(&mut B, bool) -> bool>;
type MemoryPlot<B> = Box<dyn FnMut(&B)>;
type Layers<B> = Box<dyn FnMut(&mut B, Vec<aqua_transport::MotionLayer>) -> Result<(), GpuError>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Presentation {
    Window,
    Page,
}

#[derive(Clone, Copy, Debug)]
enum LastAttempt {
    Completed,
    Failed(Retry),
}

#[derive(Clone, Copy, Debug)]
struct Retry {
    at: Instant,
    delay: Duration,
}

impl Retry {
    fn after(delay: Duration, now: Instant) -> Self {
        Self {
            at: now + delay,
            delay,
        }
    }

    fn first(now: Instant) -> Self {
        Self::after(FRAME_INTERVAL, now)
    }

    fn failed_again(self, now: Instant) -> Self {
        match self.at <= now {
            true => Self::after(self.delay.saturating_mul(2), now),
            false => self,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Content {
    revision: u64,
    viewport: Option<(Size, f32)>,
}

impl Content {
    fn of(side: &RenderSide) -> Self {
        Self {
            revision: side.scene().revision(),
            viewport: side.viewport(),
        }
    }
}

struct DamageStage<B> {
    enabled: fn(&B) -> bool,
    planner: DamagePlanner,
    slot: DamageSlot,
    runs: SharedRuns,
}

pub struct GpuFrames<B: GpuBackend<Error = GpuError> + 'static, C: HostClock = MonotonicClock> {
    host: GpuRenderHost<B, Lowering, C>,
    surface: SurfaceId,
    stats: Arc<RenderStats>,
    hint: PresentHint,
    maintenance: Option<Maintenance<B>>,
    idle_release: Option<Release<B>>,
    pressure: Option<Pressure<B>>,
    probe: Option<RepaintProbe<B>>,
    owed: Option<OwedFrame<B>>,
    last_attempt: LastAttempt,
    attempted: Option<Content>,
    visibility: Option<Visibility<B>>,
    memory_plot: Option<MemoryPlot<B>>,
    memory_plotted: Option<WallInstant>,
    since_maintenance: u64,
    eviction_due: bool,
    counted: HostCounters,
    damage: Option<DamageStage<B>>,
    repaint_ratio: f32,
    compositor: Compositor<B>,
    presentation: Presentation,
}

enum Compositor<B> {
    InFrame,
    Lifting(Layers<B>),
    Fallen { error: GpuError, shown: bool },
}

impl<B: GpuBackend<Error = GpuError> + 'static> GpuFrames<B> {
    pub fn new(
        backend: B,
        surface: SurfaceId,
        extent: Extent,
        lowering: Lowering,
        externals: Receiver<ExternalUpdate>,
        stats: Arc<RenderStats>,
    ) -> Self {
        Self::with_clock(
            backend,
            surface,
            extent,
            lowering,
            externals,
            stats,
            MonotonicClock::from_origin(WallInstant::now()),
        )
    }
}

impl<B: GpuBackend<Error = GpuError> + 'static, C: HostClock> GpuFrames<B, C> {
    pub fn with_clock(
        backend: B,
        surface: SurfaceId,
        extent: Extent,
        lowering: Lowering,
        externals: Receiver<ExternalUpdate>,
        stats: Arc<RenderStats>,
        clock: C,
    ) -> Self {
        let clear = lowering.clear_color();
        let lowering = lowering.with_externals(externals).with_stats(stats.clone());
        let config = HostConfig {
            frame_interval: FRAME_INTERVAL,
            ..HostConfig::offscreen(clear)
        };
        let host = GpuRenderHost::new(backend, lowering, clock, config).adopting(surface, extent);
        Self {
            host,
            surface,
            stats,
            hint: PresentHint::Vsync,
            maintenance: None,
            idle_release: None,
            pressure: None,
            probe: None,
            owed: None,
            last_attempt: LastAttempt::Completed,
            attempted: None,
            visibility: None,
            memory_plot: None,
            memory_plotted: None,
            since_maintenance: 0,
            eviction_due: false,
            counted: HostCounters::default(),
            damage: None,
            repaint_ratio: 1.0,
            compositor: Compositor::InFrame,
            presentation: Presentation::Window,
        }
    }

    pub fn with_layers(
        mut self,
        layers: impl FnMut(&mut B, Vec<aqua_transport::MotionLayer>) -> Result<(), GpuError> + 'static,
    ) -> Self {
        aqua_transport::Lowering::lift_pulses(self.host.lowering_mut(), true);
        self.compositor = Compositor::Lifting(Box::new(layers));
        self
    }

    pub fn compositor_failure(&self) -> Option<&GpuError> {
        match &self.compositor {
            Compositor::Fallen { error, .. } => Some(error),
            Compositor::InFrame | Compositor::Lifting(_) => None,
        }
    }

    fn compose_layers(&mut self) {
        let Some(layers) = self.host.take_layers() else {
            return;
        };
        let Compositor::Lifting(compose) = &mut self.compositor else {
            return;
        };
        if let Err(error) = compose(self.host.backend_mut(), layers) {
            crate::profile::note(|| format!("compositor layers failed: {error}"));
            self.stats.failures.fetch_add(1, Ordering::Relaxed);
            self.compositor = Compositor::Fallen {
                error,
                shown: false,
            };
            aqua_transport::Lowering::lift_pulses(self.host.lowering_mut(), false);
            self.invalidate();
        }
    }

    pub fn with_damage(self, slot: DamageSlot, runs: SharedRuns) -> Self {
        self.with_damage_if(slot, runs, |_| true)
    }

    pub(crate) fn with_damage_if(
        mut self,
        slot: DamageSlot,
        runs: SharedRuns,
        enabled: fn(&B) -> bool,
    ) -> Self {
        self.damage = Some(DamageStage {
            enabled,
            planner: DamagePlanner::new(),
            slot,
            runs,
        });
        self
    }

    pub fn on_page(mut self) -> Self {
        self.presentation = Presentation::Page;
        self
    }

    pub fn with_hint(mut self, hint: PresentHint) -> Self {
        self.hint = hint;
        self
    }

    fn prepare_present(&mut self) {
        self.host.set_present(self.present_hint());
    }

    pub fn with_inspector(mut self, inspector: Inspector) -> Self {
        self.host.set_inspector(inspector);
        self
    }

    pub fn with_maintenance(mut self, maintenance: impl FnMut(&mut B) + 'static) -> Self {
        self.maintenance = Some(Box::new(maintenance));
        self
    }

    pub fn with_idle_release(mut self, release: impl FnMut(&mut B) + 'static) -> Self {
        self.idle_release = Some(Box::new(release));
        self
    }

    pub fn with_repaint_probe(
        mut self,
        probe: impl Fn(&B, SurfaceId, &[Rect]) -> Option<Rect> + 'static,
    ) -> Self {
        self.probe = Some(Box::new(probe));
        self
    }

    pub fn with_owed_frames(
        mut self,
        owed: impl Fn(&B, SurfaceId) -> Option<Duration> + 'static,
    ) -> Self {
        self.owed = Some(Box::new(owed));
        self
    }

    pub fn with_pressure(mut self, pressure: impl FnMut(&mut B) -> bool + 'static) -> Self {
        self.pressure = Some(Box::new(pressure));
        self
    }

    pub fn with_visibility(
        mut self,
        visibility: impl FnMut(&mut B, bool) -> bool + 'static,
    ) -> Self {
        self.visibility = Some(Box::new(visibility));
        self
    }

    pub fn with_memory_plot(mut self, plot: impl FnMut(&B) + 'static) -> Self {
        self.memory_plot = Some(Box::new(plot));
        self
    }

    pub fn backend(&self) -> &B {
        self.host.backend()
    }

    pub fn backend_mut(&mut self) -> &mut B {
        self.host.backend_mut()
    }

    pub fn surface(&self) -> SurfaceId {
        self.surface
    }

    pub fn host(&self) -> &GpuRenderHost<B, Lowering, C> {
        &self.host
    }

    fn present_hint(&self) -> PresentHint {
        match self.stats.immediate.load(Ordering::Relaxed) {
            true => PresentHint::Immediate,
            false => self.hint,
        }
    }

    fn stage_damage(&mut self, side: &RenderSide) {
        let refreshed = self.host.lowering_mut().take_refreshed_images();
        let Some(stage) = self.damage.as_mut() else {
            return;
        };
        let mut plan = match side.viewport() {
            _ if !(stage.enabled)(self.host.backend()) => {
                stage.planner.invalidate();
                Plan::Full
            }
            _ if self.host.retains_solid_geometry(side) => {
                super::damage::full_because(|| "solid geometry is retained".to_owned())
            }
            Some((size, scale)) => {
                let lifted = self.host.lowering_mut().lifted_pulses(side.scene());
                let planned = stage.planner.plan(
                    side.scene(),
                    &stage.runs,
                    size,
                    scale,
                    LastLowering {
                        lifted: &lifted,
                        refreshed: &refreshed,
                        ..self.host.lowering().last_report().last_lowering()
                    },
                );
                match self.host.lowering().needs_full_frame() {
                    true => super::damage::full_because(|| {
                        "a transition is running or the shown frame is unknown".to_owned()
                    }),
                    false => planned,
                }
            }
            None => super::damage::full_because(|| "the window has no viewport yet".to_owned()),
        };
        let region = match (&plan, &self.probe) {
            (Plan::Regions(rects), Some(probe)) => probe(self.host.backend(), self.surface, rects),
            _ => None,
        };
        let expanded = region.map(|region| stage.planner.repaint_bounds(region));
        if expanded != region
            && let Some(expanded) = expanded
        {
            plan = Plan::Regions(vec![expanded]);
        }
        let mut repaint = expanded.map(|region| stage.planner.repaint(region));
        let layered_frame = repaint.is_some_and(|repaint| {
            side.viewport().is_some_and(|(size, scale)| {
                let frame = (size.w * scale) * (size.h * scale);
                repaint.drawn != repaint.shown
                    && repaint.drawn.w * repaint.drawn.h > frame * super::damage::FULL_AREA_RATIO
            })
        });
        if layered_frame {
            plan = super::damage::full_because(|| {
                "the backdrop under the damage spans most of the frame".to_owned()
            });
            repaint = None;
        }
        let region = repaint.map(|repaint| repaint.shown);
        let stats = &self.stats;
        match &plan {
            Plan::Full => {
                stats.full_frames.fetch_add(1, Ordering::Relaxed);
            }
            Plan::Regions(rects) => {
                stats.partial_frames.fetch_add(1, Ordering::Relaxed);
                let pixels: f64 = rects.iter().map(|r| f64::from(r.w) * f64::from(r.h)).sum();
                stats
                    .damaged_pixels
                    .fetch_add(pixels as u64, Ordering::Relaxed);
            }
        }
        self.repaint_ratio = match (&plan, region, side.viewport()) {
            (Plan::Regions(_), Some(region), Some((size, scale))) => {
                let frame = (size.w * scale) * (size.h * scale);
                (region.w * region.h / frame.max(1.0)).clamp(0.0, 1.0)
            }
            _ => 1.0,
        };
        crate::profile::note(|| match &plan {
            Plan::Full => "plan=full".to_string(),
            Plan::Regions(rects) => format!(
                "plan=regions:{} bound={:?} repaint={repaint:?}",
                rects.len(),
                rects.iter().copied().reduce(Rect::union)
            ),
        });
        self.host.lowering_mut().set_repaints(repaint.as_slice());
        *stage.slot.borrow_mut() = match plan {
            Plan::Full => None,
            Plan::Regions(rects) => Some(rects),
        };
    }

    fn settle_damage(&mut self, feedback: &[Feedback]) {
        let Some(stage) = self.damage.as_mut() else {
            return;
        };
        *stage.slot.borrow_mut() = None;
        let clean = feedback
            .iter()
            .any(|item| matches!(item, Feedback::Presented(_)))
            && !feedback
                .iter()
                .any(|item| matches!(item, Feedback::DeviceLost));
        match clean {
            true => stage.planner.commit(),
            false => stage.planner.invalidate(),
        }
    }

    fn settle_attempt(&mut self, content: Content, failed: bool) {
        let now = self.host.now();
        let same = self.attempted.replace(content) == Some(content);
        self.last_attempt = match (failed || self.host.needs_recovery(), self.last_attempt) {
            (false, _) => LastAttempt::Completed,
            (true, LastAttempt::Failed(retry)) if same => {
                LastAttempt::Failed(retry.failed_again(now))
            }
            (true, _) => LastAttempt::Failed(Retry::first(now)),
        };
    }

    fn maintain(&mut self) -> Vec<Feedback> {
        if let Some(maintenance) = self.maintenance.as_mut() {
            maintenance(self.host.backend_mut());
        }
        let pressed = self
            .pressure
            .as_mut()
            .is_some_and(|pressure| pressure(self.host.backend_mut()));
        match pressed {
            true => {
                self.stats.trims.fetch_add(1, Ordering::Relaxed);
                self.host.evict()
            }
            false => Vec::new(),
        }
    }

    fn plot_memory(&mut self) {
        let due = self
            .memory_plotted
            .is_none_or(|at| at.elapsed() >= MEMORY_PLOT_INTERVAL);
        if let (Some(plot), true) = (&mut self.memory_plot, due && crate::profile::plotting()) {
            self.memory_plotted = Some(WallInstant::now());
            plot(self.host.backend());
        }
    }

    fn account(&mut self) {
        let counters = self.host.counters();
        let stats = &self.stats;
        stats.recoveries.fetch_add(
            u64::from(counters.losses - self.counted.losses),
            Ordering::Relaxed,
        );
        if counters.failed > self.counted.failed {
            stats
                .failures
                .fetch_add(counters.failed - self.counted.failed, Ordering::Relaxed);
            if let Some(error) = self.host.last_error() {
                eprintln!("aqua: render failed: {error}");
            }
        }
        let presented = counters.presented - self.counted.presented;
        stats.frames.fetch_add(presented, Ordering::Relaxed);
        self.counted = counters;
        if presented > 0
            && let Some(record) = self.host.last_record()
        {
            RenderStats::add(
                &stats.execute_ns,
                Some(&stats.execute_max_ns),
                Duration::from_micros(record.cpu_micros),
            );
            RenderStats::add(
                &stats.present_ns,
                None,
                Duration::from_micros(record.present_queued_micros),
            );
            if let Some(gpu) = record.gpu_micros {
                stats
                    .gpu_ns
                    .store(gpu.saturating_mul(1000), Ordering::Relaxed);
            }
        }
    }
}

impl<B: GpuBackend<Error = GpuError> + 'static, C: HostClock> Drop for GpuFrames<B, C> {
    fn drop(&mut self) {
        if let Some(mut maintenance) = self.maintenance.take() {
            maintenance(self.host.backend_mut());
        }
    }
}

impl<B: GpuBackend<Error = GpuError> + 'static, C: HostClock> FrameTarget for GpuFrames<B, C> {
    fn paced(&self) -> bool {
        match self.presentation {
            Presentation::Page => false,
            Presentation::Window => !self.host.backend().capabilities().features.window_surfaces,
        }
    }

    fn animation_interval(&self, fallback: Duration) -> Duration {
        match (
            self.present_hint(),
            self.host.backend().capabilities().features.window_surfaces,
        ) {
            _ if self.presentation == Presentation::Page => Duration::ZERO,
            (PresentHint::Vsync, true) => Duration::ZERO,
            _ => fallback.max(Duration::from_nanos(4_166_667)),
        }
    }

    fn wait_frame(&mut self) {
        self.prepare_present();
        self.host.wait_frame();
    }

    fn trim_in(&mut self) -> Option<Duration> {
        if self.eviction_due {
            return Some(Duration::ZERO);
        }
        let after = match self.stats.hidden.load(Ordering::Acquire) {
            true => aqua_transport::IDLE_TRIM_AFTER,
            false => aqua_transport::VISIBLE_IDLE_TRIM_AFTER,
        };
        self.host.idle_trim_in(after)
    }

    fn trim(&mut self) -> Vec<Feedback> {
        self.eviction_due = false;
        self.since_maintenance = 0;
        self.stats.trims.fetch_add(1, Ordering::Relaxed);
        if let Some(maintenance) = self.maintenance.as_mut() {
            maintenance(self.host.backend_mut());
        }
        let feedback = self.host.trim();
        if let (LastAttempt::Completed, true) = (self.last_attempt, self.host.needs_recovery()) {
            self.last_attempt = LastAttempt::Failed(Retry::first(self.host.now()));
        }
        if let Some(release) = self.idle_release.as_mut() {
            release(self.host.backend_mut());
            match self.stats.hidden.load(Ordering::Acquire) {
                true => crate::mem_probe::return_memory_to_os(),
                false => crate::mem_probe::compact_heap(),
            }
        }
        self.account();
        self.plot_memory();
        feedback
    }

    fn present(&mut self, side: &mut RenderSide, frame: FrameId) -> Vec<Feedback> {
        if let Compositor::Fallen { shown, .. } = &mut self.compositor {
            *shown = true;
        }
        self.prepare_present();
        aqua_transport::Lowering::sync(self.host.lowering_mut());
        let staging = WallInstant::now();
        self.stage_damage(side);
        crate::profile::note(|| format!("damage_us={}", staging.elapsed().as_micros()));
        let content = Content::of(side);
        let failures = self.host.counters().failed;
        let mut feedback = self.host.execute(side, frame);
        let failed = self.host.counters().failed > failures;
        self.compose_layers();
        self.settle_damage(&feedback);
        self.since_maintenance += 1;
        if self.since_maintenance >= MAINTENANCE_FRAMES {
            self.since_maintenance = 0;
            feedback.extend(self.maintain());
        }
        self.settle_attempt(content, failed);
        self.account();
        self.plot_memory();
        feedback
    }

    fn maintenance_in(&mut self) -> Option<Duration> {
        let now = self.host.now();
        let hidden = self.stats.hidden.load(Ordering::Acquire);
        match (hidden, self.last_attempt, &self.owed) {
            (true, ..) | (false, LastAttempt::Completed, None) => None,
            (false, LastAttempt::Completed, Some(owed)) => owed(self.host.backend(), self.surface),
            (false, LastAttempt::Failed(retry), _) => Some(retry.at.saturating_duration_since(now)),
        }
    }

    fn maintenance(&mut self) -> bool {
        self.maintenance_in() == Some(Duration::ZERO)
    }

    fn invalidate(&mut self) {
        if let Some(stage) = self.damage.as_mut() {
            stage.planner.invalidate();
        }
    }

    fn visibility(&mut self, hidden: bool) {
        if let LastAttempt::Failed(_) = self.last_attempt {
            self.last_attempt = LastAttempt::Failed(Retry::first(self.host.now()));
        }
        if let Some(visibility) = self.visibility.as_mut()
            && visibility(self.host.backend_mut(), hidden)
        {
            self.eviction_due = true;
        }
    }

    fn repaint(&self) -> Repaint {
        if let LastAttempt::Failed(_) = self.last_attempt {
            return Repaint::Settled;
        }
        if matches!(self.compositor, Compositor::Fallen { shown: false, .. })
            || self.host.lowering().refreshes_images()
        {
            return Repaint::NextFrame;
        }
        let report = self.host.lowering().last_report();
        let transition = self.host.lowering().transition_active();
        crate::profile::note(|| {
            format!(
                "animation=pulse:{},spin:{},shader:{},shimmer:{},transition:{}",
                report.pulsing,
                report.spinning,
                report.shader_animation,
                report.shimmering,
                transition
            )
        });
        let composited = match self.presentation {
            Presentation::Window => self.repaint_ratio,
            Presentation::Page => 1.0,
        };
        Repaint::from_report(report, transition, composited)
    }
}

pub type TargetInit = Box<dyn FnOnce() -> Result<Box<dyn FrameTarget>, String> + Send>;
