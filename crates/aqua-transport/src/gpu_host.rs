use aqua_protocol::probe::{self, Metric, Phase};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::retained::{fingerprint_commands, RetainedPlan};
use aqua_core::{Oklch, Size};
use aqua_graph::{plan_repaint_parts, Extent, FramePlan};
use aqua_protocol::{
    DeviceStatus, Feedback, FrameId, FrameInputs, FrameReport, GpuBackend, GpuError, Instant,
    PresentHint, SurfaceId, SurfaceTarget,
};
use aqua_runtime::RenderSide;

use crate::inspector::{FrameRecord, Inspector};
use crate::lower::{LowerContext, Lowering, TrimRequest};
use crate::thread::RenderHost;
use crate::trim::{TrimAction, TrimInput, TrimPolicy};

pub trait Clock: 'static {
    fn now(&mut self) -> Instant;
}

#[derive(Clone, Copy, Debug)]
pub struct MonotonicClock {
    origin: web_time::Instant,
}

impl MonotonicClock {
    #[must_use]
    pub fn from_origin(origin: web_time::Instant) -> Self {
        Self { origin }
    }
}

impl Clock for MonotonicClock {
    fn now(&mut self) -> Instant {
        Instant::from_nanos(u64::try_from(self.origin.elapsed().as_nanos()).unwrap_or(u64::MAX))
    }
}

#[derive(Clone, Debug, Default)]
pub struct SharedClock {
    nanos: Arc<AtomicU64>,
}

impl SharedClock {
    pub fn set(&self, now: Instant) {
        self.nanos.store(now.as_nanos(), Ordering::SeqCst);
    }

    pub fn advance(&self, by: Duration) {
        self.nanos.fetch_add(
            u64::try_from(by.as_nanos()).unwrap_or(u64::MAX),
            Ordering::SeqCst,
        );
    }
}

impl Clock for SharedClock {
    fn now(&mut self) -> Instant {
        Instant::from_nanos(self.nanos.load(Ordering::SeqCst))
    }
}

#[derive(Clone, Copy, Debug)]
pub enum SurfaceKind {
    Offscreen,
    Native {
        window: aqua_protocol::WindowId,
        hwnd: u64,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct HostConfig {
    pub surface: SurfaceKind,
    pub clear: Oklch,
    pub present: PresentHint,
    pub frame_interval: Duration,
}

impl HostConfig {
    #[must_use]
    pub fn offscreen(clear: Oklch) -> Self {
        Self {
            surface: SurfaceKind::Offscreen,
            clear,
            present: PresentHint::Immediate,
            frame_interval: Duration::ZERO,
        }
    }

    #[must_use]
    pub fn native(window: aqua_protocol::WindowId, hwnd: u64, clear: Oklch) -> Self {
        Self {
            surface: SurfaceKind::Native { window, hwnd },
            clear,
            present: PresentHint::Vsync,
            frame_interval: Duration::from_nanos(16_666_667),
        }
    }

    fn target(&self, extent: Extent) -> SurfaceTarget {
        match self.surface {
            SurfaceKind::Offscreen => SurfaceTarget::Offscreen(extent),
            SurfaceKind::Native { window, hwnd } => {
                SurfaceTarget::Native(aqua_protocol::NativeSurface {
                    window,
                    hwnd,
                    extent,
                })
            }
        }
    }
}

struct Live {
    surface: SurfaceId,
    extent: Extent,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostCounters {
    pub presented: u64,
    pub failed: u64,
    pub losses: u32,
    pub trimmed: u64,
    pub plans_built: u64,
    pub plans_reused: u64,
}

pub struct GpuRenderHost<B: GpuBackend<Error = GpuError>, L: Lowering, C: Clock> {
    backend: B,
    lowering: L,
    clock: C,
    config: HostConfig,
    inspector: Option<Inspector>,
    live: Option<Live>,
    slot_acquired: bool,
    lost: bool,
    presented: u64,
    failed: u64,
    losses: u32,
    trimmed: u64,
    trim: TrimPolicy,
    last: Option<FrameRecord>,
    last_error: Option<String>,
    solids: Option<crate::solid::Solids>,
    solids_rejected: Option<crate::solid::Key>,
    retained: RetainedPlan,
    plans_built: u64,
    plans_reused: u64,
    layers: Option<Vec<crate::MotionLayer>>,
}

fn release<B: GpuBackend<Error = GpuError>>(
    backend: &mut B,
    surface: SurfaceId,
) -> Result<(), GpuError> {
    match backend.destroy_surface(surface) {
        Ok(()) | Err(GpuError::UnknownSurface(_)) | Err(GpuError::Unsupported(_)) => Ok(()),
        Err(error) => Err(error),
    }
}

fn extent_of(size: Size, scale: f32) -> Extent {
    let px = |logical: f32| (logical * scale).round().max(1.0) as u32;
    Extent {
        width: px(size.w),
        height: px(size.h),
    }
}

impl<B, L, C> GpuRenderHost<B, L, C>
where
    B: GpuBackend<Error = GpuError> + 'static,
    L: Lowering,
    C: Clock,
{
    pub fn new(backend: B, lowering: L, clock: C, config: HostConfig) -> Self {
        Self {
            backend,
            lowering,
            clock,
            config,
            inspector: None,
            live: None,
            slot_acquired: false,
            lost: false,
            presented: 0,
            failed: 0,
            losses: 0,
            trimmed: 0,
            trim: TrimPolicy::new(),
            last: None,
            last_error: None,
            solids: None,
            solids_rejected: None,
            retained: RetainedPlan::default(),
            plans_built: 0,
            plans_reused: 0,
            layers: None,
        }
    }

    #[must_use]
    pub fn adopting(mut self, surface: SurfaceId, extent: Extent) -> Self {
        self.live = Some(Live { surface, extent });
        self
    }

    #[must_use]
    pub fn counters(&self) -> HostCounters {
        HostCounters {
            presented: self.presented,
            failed: self.failed,
            losses: self.losses,
            trimmed: self.trimmed,
            plans_built: self.plans_built,
            plans_reused: self.plans_reused,
        }
    }

    #[must_use]
    pub fn last_record(&self) -> Option<&FrameRecord> {
        self.last.as_ref()
    }

    #[must_use]
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    #[must_use]
    pub fn needs_recovery(&self) -> bool {
        self.lost
    }

    #[must_use]
    pub fn now(&mut self) -> Instant {
        self.clock.now()
    }

    pub fn set_present(&mut self, hint: PresentHint) {
        self.config.present = hint;
    }

    #[must_use]
    pub fn lowering(&self) -> &L {
        &self.lowering
    }

    pub fn lowering_mut(&mut self) -> &mut L {
        &mut self.lowering
    }

    pub fn take_layers(&mut self) -> Option<Vec<crate::MotionLayer>> {
        self.layers.take()
    }

    #[must_use]
    pub fn with_inspector(mut self, inspector: Inspector) -> Self {
        self.inspector = Some(inspector);
        self
    }

    pub fn set_inspector(&mut self, inspector: Inspector) {
        self.inspector = Some(inspector);
    }

    #[must_use]
    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    #[must_use]
    pub fn surface(&self) -> Option<SurfaceId> {
        self.live.as_ref().map(|live| live.surface)
    }

    fn ensure_surface(&mut self, extent: Extent) -> Result<SurfaceId, GpuError> {
        match &mut self.live {
            Some(live) if live.extent == extent => Ok(live.surface),
            Some(live) => {
                self.slot_acquired = false;
                match self.backend.resize_surface(live.surface, extent) {
                    Ok(()) => {}
                    Err(GpuError::Unsupported(_)) => {
                        release(&mut self.backend, live.surface)?;
                        live.surface = self.backend.create_surface(self.config.target(extent))?;
                    }
                    Err(error) => return Err(error),
                }
                live.extent = extent;
                Ok(live.surface)
            }
            None => {
                let surface = self.backend.create_surface(self.config.target(extent))?;
                self.live = Some(Live { surface, extent });
                Ok(surface)
            }
        }
    }

    fn acquire_slot(&mut self, surface: SurfaceId) -> Result<(), GpuError> {
        if self.slot_acquired {
            return Ok(());
        }
        self.backend
            .wait_for_frame_slot_with_hint(surface, self.config.present)?;
        self.slot_acquired = true;
        Ok(())
    }

    fn recover(&mut self) -> Result<Feedback, GpuError> {
        self.retained.clear();
        let report = self.backend.recover()?;
        self.lost = false;
        self.slot_acquired = false;
        if report.rebuilt_surfaces == 0
            && let Some(live) = self.live.take()
        {
            release(&mut self.backend, live.surface)?;
        }
        self.lowering.device_recovered();
        Ok(Feedback::DeviceRecovered)
    }

    pub fn retains_solid_geometry(&self, side: &RenderSide) -> bool {
        self.lowering.retained_solids()
            && side.viewport().is_some_and(|(size, scale)| {
                let context = LowerContext {
                    size,
                    scale,
                    now: Instant::ZERO,
                };
                self.solids.as_ref().is_some_and(|cached| {
                    cached.key == crate::solid::Key::new(side.scene(), &context)
                })
            })
    }

    fn render(
        &mut self,
        side: &mut RenderSide,
    ) -> Result<Option<(FrameReport, FrameRecord)>, GpuError> {
        let (size, scale) = side
            .viewport()
            .ok_or(GpuError::Unsupported("frame before viewport"))?;
        let extent = extent_of(size, scale);
        let surface = self.ensure_surface(extent)?;
        let wait_span = probe::span(Phase::Wait);
        self.acquire_slot(surface)?;
        drop(wait_span);
        if self.backend.defer_unavailable_frame(surface) {
            self.slot_acquired = false;
            return Ok(None);
        }
        let lower_span = probe::span(Phase::Lower);
        self.lowering.sync();
        let context = LowerContext {
            size,
            scale,
            now: self.clock.now(),
        };
        let mut solids = self.solids.take();
        if !self.lowering.retained_solids() {
            solids = None;
        } else {
            if solids
                .as_mut()
                .is_some_and(|cached| !cached.update(side.scene_mut(), &context))
            {
                solids = None;
            }
            let key = crate::solid::Key::new(side.scene(), &context);
            if solids.is_none() && self.solids_rejected != Some(key) {
                solids = crate::solid::Solids::compile(
                    side.scene_mut(),
                    &context,
                    extent,
                    self.config.clear,
                    self.backend.capabilities().plan_limits(),
                );
                self.solids_rejected = solids.is_none().then_some(key);
            }
        }
        let limits = self.backend.capabilities().plan_limits();
        let shimmer_reused = solids.is_none()
            && self
                .retained
                .get_mut(extent, self.config.clear, limits)
                .is_some_and(|plan| self.lowering.advance_shimmer(side.scene(), &context, plan));
        let mut lowered = match (solids.is_some(), shimmer_reused) {
            (true, _) | (_, true) => crate::Lowered::default(),
            (false, false) => self.lowering.lower(side.scene(), &context),
        };
        if !shimmer_reused {
            self.layers = Some(std::mem::take(&mut lowered.layers));
        }
        drop(lower_span);
        let uploaded = !lowered.uploads.textures.is_empty();
        if uploaded {
            let _span = probe::span(Phase::Upload);
            if probe::active() {
                probe::count(
                    Metric::UploadTextures,
                    lowered.uploads.textures.len() as u64,
                );
                probe::count(Metric::UploadBytes, lowered.uploads.upload_bytes());
            }
            self.backend.upload(lowered.uploads)?;
        }
        let plan_span = probe::span(Phase::Plan);
        if shimmer_reused {
            self.plans_reused += 1;
        } else if solids.is_none() {
            let input = fingerprint_commands(&lowered.commands, self.lowering.repaints());
            let reused = self
                .retained
                .reuse(extent, self.config.clear, lowered.text_tone, limits, &input)
                .is_some();
            match reused {
                true => self.plans_reused += 1,
                false => {
                    let plan = FramePlan {
                        text_tone: lowered.text_tone,
                        ..plan_repaint_parts(
                            extent,
                            self.config.clear,
                            &lowered.commands,
                            self.lowering.repaints(),
                            limits,
                        )?
                    };
                    self.retained.store(input, plan, limits);
                    self.plans_built += 1;
                }
            }
        } else {
            self.retained.clear();
        }
        drop(plan_span);
        let record_span = probe::span(Phase::Record);
        let plan = match &solids {
            Some(cached) => &cached.plan,
            None => self
                .retained
                .get()
                .ok_or(GpuError::Unsupported("retained frame plan unavailable"))?,
        };
        let report = self.backend.execute(plan, &FrameInputs::new(surface))?;
        drop(record_span);
        let present_span = probe::span(Phase::Present);
        let times = self.backend.present(surface, self.config.present)?;
        drop(present_span);
        if probe::active() {
            probe::count(Metric::Commands, lowered.commands.len() as u64);
            probe::count(Metric::Glyphs, u64::from(lowered.glyphs));
            probe::count(Metric::Passes, u64::from(report.passes));
            probe::count(Metric::Instances, u64::from(report.instances));
            probe::count(Metric::Barriers, u64::from(report.barriers));
            probe::count(Metric::TransientBytes, report.transient_bytes);
        }
        self.slot_acquired = false;
        self.lowering.frame_reported(&report);
        let command_count = u32::try_from(lowered.commands.len()).unwrap_or(u32::MAX);
        self.lowering.reclaim(lowered.commands);
        let trimmed = self.trim_after(&report, uploaded)?;
        let record = FrameRecord {
            frame: 0,
            extent: (extent.width, extent.height),
            passes: report.passes,
            instances: report.instances,
            barriers: report.barriers,
            transient_bytes: report.transient_bytes,
            commands: command_count,
            unsupported_items: lowered.unsupported,
            approximated_items: lowered.approximated,
            glyphs: lowered.glyphs,
            trimmed_entries: trimmed,
            cpu_micros: u64::try_from(report.cpu_time.as_micros()).unwrap_or(u64::MAX),
            gpu_micros: report
                .gpu_time
                .map(|t| u64::try_from(t.as_micros()).unwrap_or(u64::MAX)),
            present_queued_micros: u64::try_from(times.queued.as_micros()).unwrap_or(u64::MAX),
        };
        self.solids = solids;
        if !self.retained.bounded() {
            self.retained.clear();
        }
        Ok(Some((report, record)))
    }

    #[must_use]
    pub fn idle_trim_in(&mut self, after: Duration) -> Option<Duration> {
        let now = self.clock.now();
        self.trim
            .idle_deadline(after)
            .map(|due| due.saturating_duration_since(now))
    }

    pub fn trim(&mut self) -> Vec<Feedback> {
        self.trim.trimmed();
        self.evict()
    }

    pub fn evict(&mut self) -> Vec<Feedback> {
        let freed = self.lowering.trim(TrimRequest::Everything);
        self.trimmed += u64::try_from(freed).unwrap_or(u64::MAX);
        match self.release_trimmed() {
            Ok(()) => Vec::new(),
            Err(error) => {
                let feedback = self.record_failure(error);
                self.publish_failure();
                feedback
            }
        }
    }

    fn release_trimmed(&mut self) -> Result<(), GpuError> {
        self.retained.clear();
        let releases = self.lowering.release_uploads();
        match releases.textures.is_empty() || self.lost {
            true => Ok(()),
            false => self.backend.upload(releases),
        }
    }

    fn record_failure(&mut self, error: GpuError) -> Vec<Feedback> {
        self.failed += 1;
        self.slot_acquired = false;
        match error {
            GpuError::DeviceFailure(detail) => {
                self.lost = true;
                self.losses += 1;
                self.last_error = Some(detail);
                vec![Feedback::DeviceLost]
            }
            other => {
                self.last_error = Some(other.to_string());
                Vec::new()
            }
        }
    }

    fn trim_after(&mut self, report: &FrameReport, uploaded: bool) -> Result<u64, GpuError> {
        let now = self.clock.now();
        let action = self.trim.presented(TrimInput {
            now,
            uploaded,
            cpu_time: report.cpu_time,
            gpu_time: report.gpu_time,
            budget: self.config.frame_interval,
        });
        match action {
            TrimAction::Keep => Ok(0),
            TrimAction::Unused(frames) => {
                let freed = self.lowering.trim(TrimRequest::IdleFrames(frames));
                self.release_trimmed()?;
                let freed = u64::try_from(freed).unwrap_or(u64::MAX);
                self.trimmed += freed;
                Ok(freed)
            }
        }
    }

    fn publish_failure(&self) {
        let Some(inspector) = &self.inspector else {
            return;
        };
        inspector.update(|snapshot| {
            snapshot.frames_failed = self.failed;
            snapshot.device_losses = self.losses;
            snapshot.last_error.clone_from(&self.last_error);
        });
    }

    fn publish_frame(&self, side: &RenderSide, record: FrameRecord) {
        let Some(inspector) = &self.inspector else {
            return;
        };
        let (presented, failed, losses) = (self.presented, self.failed, self.losses);
        let (items, tracks) = (side.scene().len(), side.tracks().len());
        inspector.update(|snapshot| {
            snapshot.frames_presented = presented;
            snapshot.frames_failed = failed;
            snapshot.device_losses = losses;
            snapshot.scene_items = items;
            snapshot.tracks = tracks;
            snapshot.last = Some(record);
        });
    }
}

impl<B, L, C> RenderHost for GpuRenderHost<B, L, C>
where
    B: GpuBackend<Error = GpuError> + 'static,
    L: Lowering,
    C: Clock,
{
    fn present_time(&mut self) -> Instant {
        self.clock.now() + self.config.frame_interval
    }

    fn wait_frame(&mut self) {
        if self.lost {
            return;
        }
        if let Some(surface) = self.surface()
            && self.acquire_slot(surface).is_err()
        {
            self.slot_acquired = false;
        }
    }

    fn execute(&mut self, side: &mut RenderSide, frame: FrameId) -> Vec<Feedback> {
        let mut feedback = Vec::new();
        if self.lost {
            match self.recover() {
                Ok(recovered) => feedback.push(recovered),
                Err(error) => {
                    self.failed += 1;
                    self.last_error = Some(format!("recover the GPU device: {error}"));
                    self.publish_failure();
                    feedback.push(Feedback::DeviceLost);
                    return feedback;
                }
            }
        }
        let Some(outcome) = self.render(side).transpose() else {
            return feedback;
        };
        side.scene_mut().drain_changes();
        side.scene_mut().drain_removed();
        side.scene_mut().take_structure_changed();
        match outcome {
            Ok((report, mut record)) => {
                record.frame = frame;
                self.last = Some(record.clone());
                self.presented += 1;
                feedback.push(Feedback::Presented(frame));
                if report.device == DeviceStatus::Lost {
                    self.lost = true;
                    self.losses += 1;
                    feedback.push(Feedback::DeviceLost);
                }
                self.publish_frame(side, record);
            }
            Err(error) => {
                feedback.extend(self.record_failure(error));
                self.publish_failure();
            }
        }
        feedback
    }
}
