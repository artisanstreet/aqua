use std::collections::{HashMap, HashSet};
use std::time::Duration;

use aqua_graph::{Extent, PaintCommand};
use aqua_protocol::{GpuError, SurfaceId};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSNumber, NSString};
use objc2_quartz_core::{
    CABasicAnimation, CAKeyframeAnimation, CALayer, CAMediaTiming, CAMetalLayer, CATransaction,
};

use super::placement::{place, Axis, Frame, Placement, Request};

const OPACITY: &str = "opacity";
const ROTATION: &str = "transform.rotation.z";

pub type ContentLayer = Retained<CAMetalLayer>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OverlayKey {
    pub index: u32,
    pub generation: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Motion {
    Breathing { period: Duration, opacity: Vec<f32> },
    Turning { period: Duration, center: [f32; 2] },
}

impl Motion {
    fn pivot(&self) -> Option<[f32; 2]> {
        match self {
            Motion::Breathing { .. } => None,
            Motion::Turning { center, .. } => Some(*center),
        }
    }

    fn key(&self) -> &'static str {
        match self {
            Motion::Breathing { .. } => OPACITY,
            Motion::Turning { .. } => ROTATION,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lifted {
    pub key: OverlayKey,
    pub origin: [i32; 2],
    pub extent: Extent,
    pub clip: Option<[i32; 4]>,
    pub motion: Motion,
    pub commands: Vec<PaintCommand>,
}

pub trait OverlayHost {
    fn generation(&self) -> u32;
    fn create_surface(
        &mut self,
        layer: ContentLayer,
        extent: Extent,
    ) -> Result<SurfaceId, GpuError>;
    fn render(
        &mut self,
        surface: SurfaceId,
        extent: Extent,
        commands: &[PaintCommand],
    ) -> Result<(), GpuError>;
    fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), GpuError>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct OverlayState {
    pub key: OverlayKey,
    pub surface: SurfaceId,
    pub container: Frame,
    pub masks: bool,
    pub content: Frame,
    pub animation: &'static str,
}

struct Entry {
    surface: SurfaceId,
    container: Retained<CALayer>,
    content: Retained<CAMetalLayer>,
    placement: Placement,
    request: Request,
    motion: Motion,
    commands: Vec<PaintCommand>,
}

pub struct Overlay {
    parent: Retained<CAMetalLayer>,
    generation: u32,
    entries: HashMap<OverlayKey, Entry>,
    release_on_drop: Box<dyn FnMut(SurfaceId)>,
}

fn transaction<T>(change: impl FnOnce() -> T) -> T {
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    let changed = change();
    CATransaction::commit();
    changed
}

fn rect(frame: Frame) -> CGRect {
    CGRect {
        origin: CGPoint {
            x: frame.x,
            y: frame.y,
        },
        size: CGSize {
            width: frame.width,
            height: frame.height,
        },
    }
}

fn arrange(container: &CALayer, content: &CAMetalLayer, placement: Placement, scale: f64) {
    container.setFrame(rect(placement.container));
    container.setMasksToBounds(placement.masks);
    let frame = placement.content;
    content.setContentsScale(scale);
    content.setBounds(rect(Frame {
        x: 0.0,
        y: 0.0,
        ..frame
    }));
    content.setAnchorPoint(CGPoint {
        x: placement.anchor[0],
        y: placement.anchor[1],
    });
    content.setPosition(CGPoint {
        x: frame.x + placement.anchor[0] * frame.width,
        y: frame.y + placement.anchor[1] * frame.height,
    });
}

fn animate(content: &CAMetalLayer, motion: &Motion, placement: Placement) {
    [OPACITY, ROTATION]
        .into_iter()
        .for_each(|key| content.removeAnimationForKey(&NSString::from_str(key)));
    let animation: Retained<objc2_quartz_core::CAAnimation> = match motion {
        Motion::Breathing { period, opacity } => {
            let animation =
                CAKeyframeAnimation::animationWithKeyPath(Some(&NSString::from_str(OPACITY)));
            let last = opacity.len().saturating_sub(1).max(1) as f64;
            let values: Vec<Retained<AnyObject>> = opacity
                .iter()
                .map(|value| {
                    Retained::into_super(Retained::into_super(Retained::into_super(
                        NSNumber::new_f32(*value),
                    )))
                })
                .collect();
            let times: Vec<Retained<NSNumber>> = (0..opacity.len())
                .map(|index| NSNumber::new_f64(index as f64 / last))
                .collect();
            unsafe { animation.setValues(Some(&NSArray::from_retained_slice(&values))) };
            animation.setKeyTimes(Some(&NSArray::from_retained_slice(&times)));
            animation.setDuration(period.as_secs_f64());
            Retained::into_super(Retained::into_super(animation))
        }
        Motion::Turning { period, .. } => {
            let animation =
                CABasicAnimation::animationWithKeyPath(Some(&NSString::from_str(ROTATION)));
            let from = NSNumber::new_f64(0.0);
            let to = NSNumber::new_f64(placement.turn);
            unsafe {
                animation.setFromValue(Some(&from));
                animation.setToValue(Some(&to));
            }
            animation.setDuration(period.as_secs_f64());
            Retained::into_super(Retained::into_super(animation))
        }
    };
    animation.setRepeatCount(f32::INFINITY);
    animation.setRemovedOnCompletion(false);
    content.addAnimation_forKey(&animation, Some(&NSString::from_str(motion.key())));
}

impl Overlay {
    pub fn new(
        parent: Retained<CAMetalLayer>,
        generation: u32,
        release_on_drop: impl FnMut(SurfaceId) + 'static,
    ) -> Self {
        Self {
            parent,
            generation,
            entries: HashMap::new(),
            release_on_drop: Box::new(release_on_drop),
        }
    }

    fn axis(&self) -> Axis {
        match cfg!(target_os = "macos") && !self.parent.isGeometryFlipped() {
            true => Axis::Up,
            false => Axis::Down,
        }
    }

    fn request(&self, layer: &Lifted, scale: f64) -> Request {
        Request {
            origin: layer.origin,
            extent: layer.extent,
            clip: layer.clip,
            pivot: layer.motion.pivot(),
            scale,
            parent_height: self.parent.bounds().size.height,
            axis: self.axis(),
        }
    }

    pub fn states(&self) -> Vec<OverlayState> {
        let mut states: Vec<OverlayState> = self
            .entries
            .iter()
            .map(|(key, entry)| OverlayState {
                key: *key,
                surface: entry.surface,
                container: entry.placement.container,
                masks: entry.placement.masks,
                content: entry.placement.content,
                animation: entry.motion.key(),
            })
            .collect();
        states.sort_by_key(|state| (state.key.index, state.key.generation));
        states
    }

    pub fn animation_of(&self, key: OverlayKey) -> Option<&'static str> {
        let entry = self.entries.get(&key)?;
        [OPACITY, ROTATION].into_iter().find(|name| {
            unsafe { entry.content.animationForKey(&NSString::from_str(name)) }.is_some()
        })
    }

    fn remove(host: &mut dyn OverlayHost, entry: Entry) -> Result<(), GpuError> {
        transaction(|| entry.container.removeFromSuperlayer());
        host.destroy_surface(entry.surface)
    }

    pub fn compose(
        &mut self,
        host: &mut dyn OverlayHost,
        layers: Vec<Lifted>,
        scale: f64,
    ) -> Result<(), GpuError> {
        if host.generation() != self.generation {
            self.generation = host.generation();
            let stale: Vec<Entry> = self.entries.drain().map(|(_, entry)| entry).collect();
            for entry in stale {
                transaction(|| entry.container.removeFromSuperlayer());
                match host.destroy_surface(entry.surface) {
                    Ok(()) | Err(GpuError::UnknownSurface(_)) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        let live: HashSet<OverlayKey> = layers.iter().map(|layer| layer.key).collect();
        let stale: Vec<OverlayKey> = self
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
            Self::remove(host, entry)?;
        }
        layers
            .into_iter()
            .try_for_each(|layer| self.place(host, layer, scale))
    }

    fn place(
        &mut self,
        host: &mut dyn OverlayHost,
        layer: Lifted,
        scale: f64,
    ) -> Result<(), GpuError> {
        let request = self.request(&layer, scale);
        let resized = self
            .entries
            .get(&layer.key)
            .is_some_and(|entry| entry.request.extent != layer.extent);
        if resized {
            let entry = self
                .entries
                .remove(&layer.key)
                .expect("invariant: a resized layer has an entry");
            Self::remove(host, entry)?;
        }
        let Some(entry) = self.entries.get_mut(&layer.key) else {
            let entry = self.create(host, layer, request, scale)?;
            self.entries.insert(entry.0, entry.1);
            return Ok(());
        };
        if entry.commands != layer.commands {
            host.render(entry.surface, layer.extent, &layer.commands)?;
            entry.commands = layer.commands;
        }
        let placement = place(request);
        if entry.request != request || entry.motion != layer.motion {
            transaction(|| {
                arrange(&entry.container, &entry.content, placement, scale);
                if entry.motion != layer.motion || entry.placement.turn != placement.turn {
                    animate(&entry.content, &layer.motion, placement);
                }
            });
            entry.request = request;
            entry.placement = placement;
            entry.motion = layer.motion;
        }
        Ok(())
    }

    fn create(
        &self,
        host: &mut dyn OverlayHost,
        layer: Lifted,
        request: Request,
        scale: f64,
    ) -> Result<(OverlayKey, Entry), GpuError> {
        let placement = place(request);
        let container = CALayer::new();
        let content = CAMetalLayer::new();
        transaction(|| {
            arrange(&container, &content, placement, scale);
            container.addSublayer(&content);
        });
        let surface = host.create_surface(content.clone(), layer.extent)?;
        if let Err(error) = host.render(surface, layer.extent, &layer.commands) {
            if let Err(cleanup) = host.destroy_surface(surface) {
                eprintln!(
                    "aqua: releasing failed Metal layer {}: {cleanup}",
                    surface.0
                );
            }
            return Err(error);
        }
        transaction(|| {
            animate(&content, &layer.motion, placement);
            self.parent.addSublayer(&container);
        });
        Ok((
            layer.key,
            Entry {
                surface,
                container,
                content,
                placement,
                request,
                motion: layer.motion,
                commands: layer.commands,
            },
        ))
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        transaction(|| {
            self.entries
                .values()
                .for_each(|entry| entry.container.removeFromSuperlayer())
        });
        for entry in self.entries.values() {
            (self.release_on_drop)(entry.surface);
        }
    }
}
