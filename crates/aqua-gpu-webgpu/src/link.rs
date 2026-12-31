use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

use aqua_protocol::{GpuError, SurfaceId};

use crate::{Blending, Submissions};

pub struct OwnedDevice(wgpu::Device);

impl std::ops::Deref for OwnedDevice {
    type Target = wgpu::Device;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for OwnedDevice {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

pub struct Acquired {
    pub adapter: wgpu::Adapter,
    pub device: OwnedDevice,
    pub queue: wgpu::Queue,
}

pub async fn acquire(
    instance: &wgpu::Instance,
    blending: Blending,
    compatible_surface: Option<&wgpu::Surface<'_>>,
) -> Result<Acquired, GpuError> {
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface,
            ..Default::default()
        })
        .await
        .map_err(|error| {
            GpuError::DeviceFailure(format!("request a browser GPU adapter: {error}"))
        })?;
    let required_features = match blending {
        Blending::DualSourceWhereAvailable => {
            adapter.features() & wgpu::Features::DUAL_SOURCE_BLENDING
        }
        Blending::SingleSource => wgpu::Features::empty(),
    };
    let base_limits = match adapter.get_info().backend {
        wgpu::Backend::Gl => wgpu::Limits::downlevel_webgl2_defaults(),
        _ => wgpu::Limits::default(),
    };
    let required_limits = base_limits.using_resolution(adapter.limits());
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("Aqua WebGPU"),
            required_features,
            required_limits,
            ..Default::default()
        })
        .await
        .map_err(|error| {
            GpuError::DeviceFailure(format!("request a browser GPU device: {error}"))
        })?;
    Ok(Acquired {
        adapter,
        device: OwnedDevice(device),
        queue,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    CreateSurface,
    PaintLayer,
    ResizeSurface(SurfaceId),
    Upload,
    Execute(SurfaceId),
    Present(SurfaceId),
    Readback(SurfaceId),
    Recover,
}

impl fmt::Display for Operation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CreateSurface => write!(f, "creating a surface"),
            Self::PaintLayer => write!(f, "drawing an animated browser layer"),
            Self::ResizeSurface(id) => write!(f, "resizing surface {}", id.0),
            Self::Upload => write!(f, "uploading textures"),
            Self::Execute(id) => write!(f, "executing a frame on surface {}", id.0),
            Self::Present(id) => write!(f, "presenting surface {}", id.0),
            Self::Readback(id) => write!(f, "reading back surface {}", id.0),
            Self::Recover => write!(f, "rebuilding surfaces"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultKind {
    Validation,
    OutOfMemory,
    Internal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    Scoped(Operation),
    Uncaptured,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    pub kind: FaultKind,
    pub origin: Origin,
    pub message: String,
}

impl Fault {
    fn new(error: wgpu::Error, origin: Origin) -> Self {
        let kind = match &error {
            wgpu::Error::Validation { .. } => FaultKind::Validation,
            wgpu::Error::OutOfMemory { .. } => FaultKind::OutOfMemory,
            wgpu::Error::Internal { .. } => FaultKind::Internal,
        };
        Self {
            kind,
            origin,
            message: error.to_string(),
        }
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.kind {
            FaultKind::Validation => "validation error",
            FaultKind::OutOfMemory => "out of memory",
            FaultKind::Internal => "internal error",
        };
        match &self.origin {
            Origin::Scoped(operation) => {
                write!(f, "WebGPU {kind} while {operation}: {}", self.message)
            }
            Origin::Uncaptured => write!(f, "WebGPU {kind}: {}", self.message),
        }
    }
}

pub enum Replacement {
    Pending,
    Ready(Box<Acquired>),
    Failed(GpuError),
}

pub enum Link {
    Healthy,
    Faulted(Fault),
    Lost {
        detail: String,
        replacement: Replacement,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceEvent {
    Faulted,
    Lost,
    Replaced,
    ReplacementFailed,
}

struct State {
    generation: u64,
    epoch: u64,
    link: Link,
}

#[derive(Clone)]
pub struct Shared {
    state: Arc<Mutex<State>>,
    events: async_channel::Sender<DeviceEvent>,
    pub submissions: Arc<Submissions>,
    pub instance: wgpu::Instance,
    blending: Blending,
}

pub type Events = async_channel::Receiver<DeviceEvent>;

impl Shared {
    pub fn new(instance: wgpu::Instance, blending: Blending) -> (Self, Events) {
        let (events, receiver) = async_channel::unbounded();
        let shared = Self {
            state: Arc::new(Mutex::new(State {
                generation: 0,
                epoch: 0,
                link: Link::Healthy,
            })),
            events,
            submissions: Arc::default(),
            instance,
            blending,
        };
        (shared, receiver)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .expect("invariant: no WebGPU link holder panics while holding the lock")
    }

    pub fn check(&self) -> Result<(), GpuError> {
        match &self.lock().link {
            Link::Healthy => Ok(()),
            Link::Faulted(fault) => Err(GpuError::DeviceFailure(fault.to_string())),
            Link::Lost { detail, .. } => Err(GpuError::DeviceFailure(format!(
                "WebGPU device lost: {detail}"
            ))),
        }
    }

    pub fn take(&self) -> Link {
        std::mem::replace(&mut self.lock().link, Link::Healthy)
    }

    pub fn restore(&self, link: Link) {
        self.lock().link = link;
    }

    pub fn watch(&self, device: &wgpu::Device) {
        let generation = {
            let mut state = self.lock();
            state.generation += 1;
            state.link = Link::Healthy;
            state.generation
        };
        let shared = self.clone();
        device.set_device_lost_callback(move |reason, message| {
            shared.on_lost(generation, format!("{reason:?}: {message}"));
        });
        let shared = self.clone();
        device.on_uncaptured_error(Arc::new(move |error| {
            shared.fault(generation, None, Fault::new(error, Origin::Uncaptured));
        }));
    }

    pub fn renew(&self) {
        self.lock().epoch += 1;
    }

    pub fn epoch(&self) -> u64 {
        self.lock().epoch
    }

    pub fn retire(&self) {
        self.lock().generation += 1;
        drop(self.take());
    }

    pub fn reacquire(&self) {
        self.submissions.lost();
        let generation = self.lock().generation;
        let shared = self.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let acquired = acquire(&shared.instance, shared.blending, None).await;
            let event = {
                let mut state = shared.lock();
                if state.generation != generation {
                    return;
                }
                let Link::Lost { replacement, .. } = &mut state.link else {
                    return;
                };
                match acquired {
                    Ok(acquired) => {
                        *replacement = Replacement::Ready(Box::new(acquired));
                        DeviceEvent::Replaced
                    }
                    Err(error) => {
                        *replacement = Replacement::Failed(error);
                        DeviceEvent::ReplacementFailed
                    }
                }
            };
            shared.announce(event);
        });
    }

    pub fn scope(&self, device: &wgpu::Device) -> Scope {
        let (generation, epoch) = {
            let state = self.lock();
            (state.generation, state.epoch)
        };
        Scope {
            generation,
            epoch,
            guards: [
                device.push_error_scope(wgpu::ErrorFilter::Internal),
                device.push_error_scope(wgpu::ErrorFilter::OutOfMemory),
                device.push_error_scope(wgpu::ErrorFilter::Validation),
            ],
        }
    }

    pub fn close(&self, scope: Scope, operation: Operation) {
        let Scope {
            generation,
            epoch,
            guards,
        } = scope;
        for guard in guards.into_iter().rev() {
            let popped = guard.pop();
            let shared = self.clone();
            wasm_bindgen_futures::spawn_local(async move {
                if let Some(error) = popped.await {
                    shared.fault(
                        generation,
                        Some(epoch),
                        Fault::new(error, Origin::Scoped(operation)),
                    );
                }
            });
        }
    }

    fn on_lost(&self, generation: u64, detail: String) {
        {
            let mut state = self.lock();
            if state.generation != generation || matches!(state.link, Link::Lost { .. }) {
                return;
            }
            state.link = Link::Lost {
                detail,
                replacement: Replacement::Pending,
            };
        }
        self.announce(DeviceEvent::Lost);
        self.reacquire();
    }

    fn fault(&self, generation: u64, epoch: Option<u64>, fault: Fault) {
        {
            let mut state = self.lock();
            let current =
                state.generation == generation && epoch.is_none_or(|epoch| epoch == state.epoch);
            if !current || !matches!(state.link, Link::Healthy) {
                return;
            }
            state.link = Link::Faulted(fault);
        }
        self.announce(DeviceEvent::Faulted);
    }

    fn announce(&self, event: DeviceEvent) {
        match event {
            DeviceEvent::Lost => {}
            DeviceEvent::Replaced | DeviceEvent::ReplacementFailed | DeviceEvent::Faulted => {
                self.submissions.repaint()
            }
        }
        match self.events.try_send(event) {
            Ok(()) | Err(async_channel::TrySendError::Closed(_)) => {}
            Err(async_channel::TrySendError::Full(_)) => {
                unreachable!("an unbounded device event channel is never full")
            }
        }
    }
}

pub struct Scope {
    generation: u64,
    epoch: u64,
    guards: [wgpu::ErrorScopeGuard; 3],
}
