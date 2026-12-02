use std::collections::HashMap;

use aqua_core::Oklch;
use aqua_motion::Cycle;
use aqua_graph::{plan_paint_with, Extent, PaintCommand};
use aqua_protocol::{FrameInputs, GpuBackend, GpuError, PresentHint, SurfaceId, WindowId};
use aqua_transport::{Breathing, LayerKey, PulseLayer};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionAnimation, IDCompositionDevice,
    IDCompositionEffectGroup, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;

use super::gpu::WindowHandle;

const SEGMENTS: u32 = 8;

fn failed(step: &'static str) -> impl FnOnce(windows::core::Error) -> GpuError {
    move |error| GpuError::DeviceFailure(format!("compositor {step}: {error}"))
}

struct Entry {
    surface: SurfaceId,
    extent: Extent,
    visual: IDCompositionVisual,
    effect: IDCompositionEffectGroup,
    origin: [i32; 2],
    clip: Option<[i32; 4]>,
    breathing: Breathing,
    commands: Vec<PaintCommand>,
}

pub(crate) struct Overlay {
    window: WindowId,
    device: IDCompositionDevice,
    root: IDCompositionVisual,
    _target: IDCompositionTarget,
    generation: u32,
    entries: HashMap<LayerKey, Entry>,
}

impl Overlay {
    pub(crate) fn create(hwnd: isize, window: WindowId, generation: u32) -> Result<Self, GpuError> {
        let device: IDCompositionDevice = unsafe { DCompositionCreateDevice(None::<&IDXGIDevice>) }
            .map_err(failed("device"))?;
        let target = unsafe { device.CreateTargetForHwnd(HWND(hwnd as *mut _), true) }
            .map_err(failed("target"))?;
        let root = unsafe { device.CreateVisual() }.map_err(failed("root visual"))?;
        unsafe { target.SetRoot(&root) }.map_err(failed("root"))?;
        unsafe { device.Commit() }.map_err(failed("commit"))?;
        Ok(Self {
            window,
            device,
            root,
            _target: target,
            generation,
            entries: HashMap::new(),
        })
    }

    pub(crate) fn compose(
        &mut self,
        backend: &mut WindowHandle,
        layers: Vec<PulseLayer>,
    ) -> Result<(), GpuError> {
        let mut changed = false;
        if backend.device_generation() != self.generation {
            self.generation = backend.device_generation();
            for (_, entry) in self.entries.drain() {
                unsafe { self.root.RemoveVisual(&entry.visual) }.map_err(failed("remove"))?;
                match backend.destroy_surface(entry.surface) {
                    Ok(()) | Err(GpuError::UnknownSurface(_)) => {}
                    Err(error) => return Err(error),
                }
            }
            changed = true;
        }
        let live: std::collections::HashSet<LayerKey> =
            layers.iter().map(|layer| layer.key).collect();
        let stale: Vec<LayerKey> = self
            .entries
            .keys()
            .filter(|key| !live.contains(key))
            .copied()
            .collect();
        for key in stale {
            let entry = self
                .entries
                .remove(&key)
                .expect("invariant: stale keys come from the entry map");
            unsafe { self.root.RemoveVisual(&entry.visual) }.map_err(failed("remove"))?;
            backend.destroy_surface(entry.surface)?;
            changed = true;
        }
        for layer in layers {
            changed |= self.place(backend, layer)?;
        }
        if changed {
            unsafe { self.device.Commit() }.map_err(failed("commit"))?;
        }
        Ok(())
    }

    fn place(&mut self, backend: &mut WindowHandle, layer: PulseLayer) -> Result<bool, GpuError> {
        let Some(entry) = self.entries.get_mut(&layer.key) else {
            let key = layer.key;
            let entry = self.create_entry(backend, layer)?;
            unsafe { self.root.AddVisual(&entry.visual, false, None) }
                .map_err(failed("add"))?;
            self.entries.insert(key, entry);
            return Ok(true);
        };
        let mut changed = false;
        if entry.extent != layer.extent {
            backend.destroy_surface(entry.surface)?;
            entry.surface = backend.create_layer_surface(self.window, layer.extent)?;
            entry.extent = layer.extent;
            let content = backend.layer_content(entry.surface)?;
            unsafe { entry.visual.SetContent(&content) }.map_err(failed("content"))?;
            render(backend, entry.surface, entry.extent, &layer.commands)?;
            entry.commands = layer.commands;
            changed = true;
        } else if entry.commands != layer.commands {
            render(backend, entry.surface, entry.extent, &layer.commands)?;
            entry.commands = layer.commands;
        }
        if entry.origin != layer.origin {
            position(&entry.visual, layer.origin)?;
            entry.origin = layer.origin;
            changed = true;
        }
        if entry.clip != layer.clip || changed {
            clip(&entry.visual, layer.clip, layer.origin)?;
            entry.clip = layer.clip;
            changed = true;
        }
        if entry.breathing != layer.breathing {
            let animation = animation(&self.device, layer.breathing)?;
            unsafe { entry.effect.SetOpacity(&animation) }.map_err(failed("opacity"))?;
            entry.breathing = layer.breathing;
            changed = true;
        }
        Ok(changed)
    }

    fn create_entry(
        &self,
        backend: &mut WindowHandle,
        layer: PulseLayer,
    ) -> Result<Entry, GpuError> {
        let surface = backend.create_layer_surface(self.window, layer.extent)?;
        let content = backend.layer_content(surface)?;
        render(backend, surface, layer.extent, &layer.commands)?;
        let visual = unsafe { self.device.CreateVisual() }.map_err(failed("visual"))?;
        unsafe { visual.SetContent(&content) }.map_err(failed("content"))?;
        position(&visual, layer.origin)?;
        clip(&visual, layer.clip, layer.origin)?;
        let effect = unsafe { self.device.CreateEffectGroup() }.map_err(failed("effect"))?;
        let animation = animation(&self.device, layer.breathing)?;
        unsafe { effect.SetOpacity(&animation) }.map_err(failed("opacity"))?;
        unsafe { visual.SetEffect(&effect) }.map_err(failed("effect"))?;
        Ok(Entry {
            surface,
            extent: layer.extent,
            visual,
            effect,
            origin: layer.origin,
            clip: layer.clip,
            breathing: layer.breathing,
            commands: layer.commands,
        })
    }
}

fn render(
    backend: &mut WindowHandle,
    surface: SurfaceId,
    extent: Extent,
    commands: &[PaintCommand],
) -> Result<(), GpuError> {
    let limits = backend.capabilities().plan_limits();
    let plan = plan_paint_with(extent, Oklch::TRANSPARENT, commands, limits)
        .map_err(GpuError::PlanRejected)?;
    backend.execute(&plan, &FrameInputs::new(surface))?;
    backend.present(surface, PresentHint::Immediate)?;
    Ok(())
}

fn position(visual: &IDCompositionVisual, origin: [i32; 2]) -> Result<(), GpuError> {
    unsafe { visual.SetOffsetX2(origin[0] as f32) }.map_err(failed("offset"))?;
    unsafe { visual.SetOffsetY2(origin[1] as f32) }.map_err(failed("offset"))
}

fn clip(
    visual: &IDCompositionVisual,
    clip: Option<[i32; 4]>,
    origin: [i32; 2],
) -> Result<(), GpuError> {
    let rect = match clip {
        Some([left, top, right, bottom]) => D2D_RECT_F {
            left: (left - origin[0]) as f32,
            top: (top - origin[1]) as f32,
            right: (right - origin[0]) as f32,
            bottom: (bottom - origin[1]) as f32,
        },
        None => D2D_RECT_F {
            left: f32::MIN,
            top: f32::MIN,
            right: f32::MAX,
            bottom: f32::MAX,
        },
    };
    unsafe { visual.SetClip2(&rect) }.map_err(failed("clip"))
}

fn animation(
    device: &IDCompositionDevice,
    breathing: Breathing,
) -> Result<IDCompositionAnimation, GpuError> {
    let animation = unsafe { device.CreateAnimation() }.map_err(failed("animation"))?;
    let period = f64::from(breathing.period_ms.max(1)) / 1000.0;
    for cubic in Cycle::pulse_segments(period, breathing.floor, SEGMENTS) {
        unsafe {
            animation.AddCubic(
                cubic.begin,
                cubic.constant,
                cubic.linear,
                cubic.quadratic,
                cubic.cubic,
            )
        }
        .map_err(failed("curve"))?;
    }
    unsafe { animation.AddRepeat(period, period) }.map_err(failed("repeat"))?;
    Ok(animation)
}
