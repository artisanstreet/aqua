use std::any::Any;
use std::collections::VecDeque;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use aqua_core::Size;
use aqua_graph::Extent;
use aqua_protocol::{RenderCommand, RenderEvent, SceneDiff, TextureRegion};
use aqua_runtime::{emit_scene_diff, RenderSide};
use aqua_scene::Scene;
use aqua_transport::{channel_with_notify, Notify, Sender as RingSender};

use super::host::{Clock, RenderStats, TargetInit};
use super::service::{NewSlot, RenderService, ServiceHandle};
use super::transition::Settings;

const RING_CAPACITY: usize = 512;

#[derive(Clone, Debug)]
pub enum ExternalUpdate {
    Image {
        layer: u64,
        width: u32,
        height: u32,
        region: TextureRegion,
        rgba: Arc<[u8]>,
    },
    Monochrome {
        layer: u64,
        image: Arc<crate::images::MonochromeImage>,
    },
    Release {
        layer: u64,
    },
    Transition(Settings),
    Clear(aqua_core::Oklch),
    ReducedMotion(bool),
    #[cfg(windows)]
    MonitorChanged,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    DesktopText(aqua_protocol::prefs::DesktopText),
}

pub(super) fn whole_region(width: u32, height: u32) -> TextureRegion {
    TextureRegion {
        x: 0,
        y: 0,
        extent: Extent::new(width, height),
    }
}

impl ExternalUpdate {
    #[must_use]
    pub fn whole_image(layer: u64, width: u32, height: u32, rgba: Arc<[u8]>) -> Self {
        Self::Image {
            layer,
            width,
            height,
            region: whole_region(width, height),
            rgba,
        }
    }
}

pub type CompositionSink = Arc<dyn Fn(Box<dyn Any + Send>) + Send + Sync>;

pub struct RenderContext {
    pub externals: Receiver<ExternalUpdate>,
    pub stats: Arc<RenderStats>,
    pub composition: CompositionSink,
    pub render: Notify,
}

pub type InitFactory = Box<dyn FnOnce(RenderContext) -> TargetInit + Send>;

pub struct RenderLink {
    service: ServiceHandle,
    slot: u64,
    commands: RingSender<Vec<RenderCommand>>,
    events: aqua_transport::Receiver<RenderEvent>,
    backlog: VecDeque<Vec<RenderCommand>>,
    externals: Sender<ExternalUpdate>,
    viewport: Option<(Size, f32)>,
    stats: Arc<RenderStats>,
    scenes_queued: u64,
}

impl RenderLink {
    #[must_use]
    pub fn slot(&self) -> u64 {
        self.slot
    }

    pub fn spawn(
        service: &RenderService,
        factory: InitFactory,
        composition: CompositionSink,
        clock: Clock,
        interval: Duration,
        wake: Notify,
    ) -> Self {
        let (externals, receiver) = channel();
        let stats = Arc::new(RenderStats::default());
        let handle = service.handle();
        let init = factory(RenderContext {
            externals: receiver,
            stats: stats.clone(),
            composition,
            render: handle.notifier(),
        });
        let (commands, command_rx) = channel_with_notify(RING_CAPACITY, handle.notifier());
        let (event_tx, events) = channel_with_notify(RING_CAPACITY, wake);
        let slot = handle.add(NewSlot {
            commands: command_rx,
            events: event_tx,
            init,
            clock,
            interval,
            stats: stats.clone(),
        });
        Self {
            service: handle,
            slot,
            commands,
            events,
            backlog: VecDeque::new(),
            externals,
            viewport: None,
            stats,
            scenes_queued: 0,
        }
    }

    pub fn set_immediate(&self, immediate: bool) {
        self.stats
            .immediate
            .store(immediate, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn set_glide(&self, gliding: bool) {
        self.stats
            .glide
            .store(gliding, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn request_trim(&self) {
        self.stats
            .trim
            .store(true, std::sync::atomic::Ordering::Release);
        self.service.wake();
    }

    pub fn set_hidden(&self, hidden: bool) {
        self.stats
            .hidden
            .store(hidden, std::sync::atomic::Ordering::Release);
        self.service.wake();
    }

    pub fn inject_device_loss(&self) {
        self.stats
            .inject_loss
            .store(true, std::sync::atomic::Ordering::Release);
        self.service.wake();
    }

    pub fn stats(&self) -> &Arc<RenderStats> {
        &self.stats
    }

    pub fn submitted(&self) -> u64 {
        self.scenes_queued
    }

    pub fn scenes_queued(&self) -> u64 {
        self.scenes_queued
    }

    pub fn backlog(&self) -> usize {
        self.backlog.len()
    }

    pub fn set_viewport(&mut self, size: Size, scale: f32) {
        if self.viewport != Some((size, scale)) {
            self.viewport = Some((size, scale));
            self.backlog
                .push_back(vec![RenderCommand::Viewport { size, scale }]);
            self.flush();
        }
    }

    pub fn push_scene(&mut self, scene: &mut Scene) -> bool {
        let diff = emit_scene_diff(scene);
        match diff.is_empty() {
            true => false,
            false => {
                self.backlog.push_back(vec![RenderCommand::Scene(diff)]);
                self.scenes_queued += 1;
                self.flush();
                true
            }
        }
    }

    pub fn push_diff(&mut self, diff: SceneDiff) {
        if !diff.is_empty() {
            self.backlog.push_back(vec![RenderCommand::Scene(diff)]);
            self.scenes_queued += 1;
        }
        self.flush();
    }

    pub fn push_commands(&mut self, commands: impl IntoIterator<Item = RenderCommand>) {
        let batch: Vec<RenderCommand> = commands.into_iter().collect();
        self.scenes_queued += batch
            .iter()
            .filter(|command| matches!(command, RenderCommand::Scene(_)))
            .count() as u64;
        if !batch.is_empty() {
            self.backlog.push_back(batch);
        }
        self.flush();
    }

    pub fn external(&self, update: ExternalUpdate) {
        if self.externals.send(update).is_ok() {
            self.stats
                .arrivals
                .fetch_add(1, std::sync::atomic::Ordering::Release);
            self.service.wake();
        }
    }

    pub fn flush(&mut self) {
        while let Some(batch) = self.backlog.pop_front() {
            match self.commands.try_send(batch) {
                Ok(()) => {}
                Err(aqua_transport::SendError::Full(batch))
                | Err(aqua_transport::SendError::Disconnected(batch)) => {
                    self.backlog.push_front(batch);
                    break;
                }
            }
        }
    }

    pub fn poll(&mut self) -> Vec<RenderEvent> {
        self.flush();
        self.events.drain(RING_CAPACITY)
    }

    pub fn wait_event(&mut self, timeout: Duration) -> Option<RenderEvent> {
        self.events.recv_timeout(Some(timeout)).ok()
    }

    pub fn shutdown(&mut self) -> Option<RenderSide> {
        self.service.remove(self.slot)
    }
}

impl Drop for RenderLink {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}
