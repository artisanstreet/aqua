use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use aqua_core::image::ImageFit;
use aqua_core::DisplayItem;
use aqua_core::{ImageId, NodeId, Rect};
use aqua_media::decode::animation::{stored::Animation, AnimationLoops};
use aqua_media::decode::Detail;
use aqua_protocol::{AquaWindowId, Instant, Next};
use aqua_runtime::Runtime;

use super::{Admission, Data, Extent, ImageAssetError, ImageAssets, ImageSubscription};
use crate::mailbox::Wake;
use crate::runtime::ExternalFrame;

pub struct ImageFrame {
    pub layer: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

pub(super) struct Upload {
    layer: u64,
    data: Data,
    frame: usize,
}

impl Upload {
    pub(super) fn rgba(self) -> ImageFrame {
        let (width, height) = self.data.dimensions(self.frame);
        ImageFrame {
            layer: self.layer,
            width,
            height,
            rgba: self.data.rgba(self.frame),
        }
    }

    pub(super) fn register(self, frame: &mut ExternalFrame<'_>) {
        if let Data::Monochrome(image) = self.data {
            frame.register_monochrome(self.layer, image);
        } else {
            let image = self.rgba();
            frame.register_image(image.layer, image.width, image.height, image.rgba);
        }
    }
}

#[derive(Clone, Copy)]
enum PreviewClock {
    Idle,
    Since(Instant),
    Finished,
}

struct PreviewInstance {
    source: ImageId,
    layer: ImageId,
    frame: usize,
    plays: u32,
    clock: PreviewClock,
    observed: Option<Instant>,
}

impl PreviewInstance {
    fn idle(&mut self) {
        if let PreviewClock::Since(_) = self.clock {
            self.clock = PreviewClock::Idle;
        }
    }

    fn pause(&mut self) {
        self.idle();
        self.observed = None;
    }

    fn advance(&mut self, animation: &Animation, now: Instant, active: bool) {
        let count = animation.frames().len();
        let last = match (self.clock, active && count > 1) {
            (PreviewClock::Finished, _) => return,
            (_, false) => return self.idle(),
            (PreviewClock::Idle, true) => {
                self.clock = PreviewClock::Since(now);
                return;
            }
            (PreviewClock::Since(last), true) => last,
        };
        let elapsed = now.saturating_duration_since(last);
        let delay = animation.frames()[self.frame].delay;
        if elapsed < delay {
            return;
        }
        let since = PreviewClock::Since(now - (elapsed - delay));
        match (self.frame + 1 == count, animation.loops()) {
            (true, AnimationLoops::Count(plays)) if self.plays + 1 >= plays.get() => {
                self.clock = PreviewClock::Finished;
            }
            (true, _) => {
                self.plays = self.plays.saturating_add(1);
                self.frame = 0;
                self.clock = since;
            }
            (false, _) => {
                self.frame += 1;
                self.clock = since;
            }
        }
    }

    fn deadline(&self, animation: &Animation) -> Option<Instant> {
        match self.clock {
            PreviewClock::Since(last) => Some(last + animation.frames()[self.frame].delay),
            PreviewClock::Idle | PreviewClock::Finished => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Shown {
    width: f32,
    height: f32,
    fit: ImageFit,
    crop: (f32, f32),
}

impl Shown {
    fn long_side(self, source: (u32, u32)) -> Option<f32> {
        let (width, height) = (source.0.max(1) as f32, source.1.max(1) as f32);
        let across = self.width / (width * self.crop.0);
        let down = self.height / (height * self.crop.1);
        let scale = match self.fit {
            ImageFit::Contain => across.min(down),
            ImageFit::Fill | ImageFit::Cover => across.max(down),
            ImageFit::None | ImageFit::ScaleDown => return None,
        };
        Some(width.max(height) * scale)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Resident {
    frame: usize,
    width: u32,
    height: u32,
}

impl Resident {
    fn bytes(self) -> u64 {
        u64::from(self.width) * u64::from(self.height) * 4
    }
}

fn wanted_detail(shown: &[Shown], extent: Extent) -> Option<Detail> {
    shown
        .iter()
        .map(|shown| shown.long_side(extent.source))
        .try_fold(0.0f32, |longest, side| side.map(|side| longest.max(side)))
        .map(Detail::covering)
}

fn affordable_detail(wanted: Detail, source: (u32, u32), available: u64) -> Option<Detail> {
    std::iter::successors(Some(wanted), |detail| detail.lower()).find(|detail| {
        let (width, height) = detail.fit(source);
        u64::from(width) * u64::from(height) * 4 <= available
    })
}

#[derive(Default)]
struct ImageState {
    resident: HashMap<ImageId, Resident>,
    visible: HashMap<ImageId, Vec<Shown>>,
    ceiling: HashMap<ImageId, Detail>,
    scene_revision: Option<(u64, aqua_core::Size, f32)>,
    started: HashMap<ImageId, Instant>,
    playback: HashMap<ImageId, super::playback::Playback>,
    pool: super::playback::Pool,
    preview_instances: HashMap<NodeId, PreviewInstance>,
    preview_layers: HashMap<ImageId, NodeId>,
    active: bool,
    released: Vec<u64>,
}

impl ImageState {
    fn source_id(&self, id: ImageId) -> ImageId {
        self.preview_layers
            .get(&id)
            .and_then(|node| self.preview_instances.get(node))
            .map_or(id, |instance| instance.source)
    }

    fn gpu_image_bytes(&self) -> u64 {
        self.resident
            .values()
            .map(|resident| resident.bytes())
            .sum()
    }

    fn prepare_preview_instances(&mut self, rt: &mut Runtime, images: &ImageAssets) {
        let found: Vec<_> = rt
            .scene()
            .ordered()
            .filter_map(|(node, item)| {
                let DisplayItem::Image { layer, .. } = item else {
                    return None;
                };
                let (aqua_core::scene::LayerKind::Media, raw) =
                    aqua_core::scene::decode_layer(*layer)?
                else {
                    return None;
                };
                let id = ImageId::from_raw(raw);
                let source = self.source_id(id);
                if !images.is_preview(source)
                    || !matches!(
                        images.ready(source),
                        Some(Data::Animation(_) | Data::Stream(_))
                    )
                {
                    return None;
                }
                Some((node, source, item.clone()))
            })
            .collect();
        let live: HashSet<_> = found.iter().map(|(node, _, _)| *node).collect();
        let stale: Vec<_> = self
            .preview_instances
            .keys()
            .filter(|node| !live.contains(node))
            .copied()
            .collect();
        for node in stale {
            if let Some(instance) = self.preview_instances.remove(&node) {
                self.preview_layers.remove(&instance.layer);
                self.release_gpu(instance.layer);
            }
        }
        for (node, source, mut item) in found {
            let replaced = self
                .preview_instances
                .get(&node)
                .is_some_and(|instance| instance.source != source);
            if replaced && let Some(instance) = self.preview_instances.remove(&node) {
                self.preview_layers.remove(&instance.layer);
                self.release_gpu(instance.layer);
            }
            if !self.preview_instances.contains_key(&node) {
                let Ok(index) = super::NEXT_IMAGE_INDEX.try_update(
                    std::sync::atomic::Ordering::Relaxed,
                    std::sync::atomic::Ordering::Relaxed,
                    |index| index.checked_add(1).filter(|next| *next != u32::MAX),
                ) else {
                    continue;
                };
                let layer = ImageId::from_raw(aqua_core::RawId {
                    index,
                    generation: 0,
                });
                self.preview_layers.insert(layer, node);
                self.preview_instances.insert(
                    node,
                    PreviewInstance {
                        source,
                        layer,
                        frame: 0,
                        plays: 0,
                        clock: PreviewClock::Idle,
                        observed: None,
                    },
                );
            }
            if let (Some(instance), DisplayItem::Image { layer, .. }) =
                (self.preview_instances.get(&node), &mut item)
            {
                *layer = aqua_core::scene::media_layer(instance.layer);
                rt.scene_mut().update(node, item);
            }
        }
    }

    fn collect_visible(&mut self, rt: &Runtime) {
        let key = (rt.scene().revision(), rt.viewport(), rt.scale());
        if self.scene_revision == Some(key) {
            return;
        }
        self.visible.clear();
        let viewport = rt.viewport();
        let density = rt.scale().max(f32::EPSILON);
        let viewport = Rect {
            x: 0.0,
            y: 0.0,
            w: viewport.w,
            h: viewport.h,
        };
        let shown = rt
            .host()
            .detached_popups(rt.tree())
            .into_iter()
            .fold(viewport, |shown, popup| shown.union(popup.bounds));
        let mut transforms = vec![aqua_core::Transform2D::IDENTITY];
        let mut clips = vec![shown];
        let mut opacities = vec![1.0f32];
        for (_, item) in rt.scene().ordered() {
            let transform = *transforms.last().unwrap();
            let world = |bounds: Rect| Rect {
                x: bounds.x * transform.a + transform.tx,
                y: bounds.y * transform.d + transform.ty,
                w: bounds.w * transform.a,
                h: bounds.h * transform.d,
            };
            match item {
                DisplayItem::PushOpacity(opacity) => {
                    opacities.push(opacities.last().unwrap() * opacity.max(0.0))
                }
                DisplayItem::PopOpacity => {
                    if opacities.len() > 1 {
                        opacities.pop();
                    }
                }
                DisplayItem::PushTransform(local) => {
                    transforms.push(local.then(transform));
                }
                DisplayItem::PopTransform => {
                    if transforms.len() > 1 {
                        transforms.pop();
                    }
                }
                DisplayItem::PushClip { bounds, .. }
                | DisplayItem::PushRoundedClip { bounds, .. }
                | DisplayItem::PushPathClip { bounds, .. } => {
                    clips.push(clips.last().unwrap().intersect(world(*bounds)))
                }
                DisplayItem::PopClip => {
                    if clips.len() > 1 {
                        clips.pop();
                    }
                }
                DisplayItem::Image {
                    bounds,
                    layer,
                    fit,
                    source,
                    opacity,
                    ..
                } if *opacities.last().unwrap() > 0.0
                    && *opacity > 0.0
                    && !world(*bounds).intersect(*clips.last().unwrap()).is_empty() =>
                {
                    if let Some((aqua_core::scene::LayerKind::Media, raw)) =
                        aqua_core::scene::decode_layer(*layer)
                    {
                        let placed = world(*bounds);
                        self.visible
                            .entry(ImageId::from_raw(raw))
                            .or_default()
                            .push(Shown {
                                width: placed.w.abs() * density,
                                height: placed.h.abs() * density,
                                fit: *fit,
                                crop: (source.w.max(f32::EPSILON), source.h.max(f32::EPSILON)),
                            });
                    }
                }
                DisplayItem::External {
                    bounds,
                    layer,
                    opacity,
                    ..
                } if *opacities.last().unwrap() > 0.0
                    && *opacity > 0.0
                    && !world(*bounds).intersect(*clips.last().unwrap()).is_empty() =>
                {
                    if let Some((aqua_core::scene::LayerKind::Media, raw)) =
                        aqua_core::scene::decode_layer(*layer)
                    {
                        self.visible.entry(ImageId::from_raw(raw)).or_default();
                    }
                }
                _ => {}
            }
        }
        self.playback.retain(|id, _| self.visible.contains_key(id));
        self.scene_revision = Some(key);
    }

    fn release_gpu(&mut self, id: ImageId) {
        self.playback.remove(&id);
        if self.resident.remove(&id).is_some() {
            self.released.push(aqua_core::scene::media_layer(id));
        }
    }

    fn selected_frame(
        &mut self,
        id: ImageId,
        data: &Data,
        images: &ImageAssets,
        now: Instant,
    ) -> (usize, Option<Instant>) {
        match data {
            Data::Still(_) | Data::Monochrome(_) => (0, None),
            Data::VideoFrame { sequence, .. } => (*sequence, None),
            Data::Stream(stream) => {
                let playback = match self.playback.entry(id) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(_) if !self.active => {
                        return (0, None)
                    }
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        match super::playback::Playback::start(stream, &mut self.pool, id, images) {
                            Ok(playback) => entry.insert(playback),
                            Err(error) => {
                                images.fail(self.source_id(id), error);
                                return (0, None);
                            }
                        }
                    }
                };
                match playback.sample(now, self.active) {
                    Ok(sample) => sample,
                    Err(error) => {
                        self.playback.remove(&id);
                        images.fail(self.source_id(id), error);
                        (0, None)
                    }
                }
            }
            Data::Animation(animation) => {
                if let Some(node) = self.preview_layers.get(&id) {
                    let instance = self.preview_instances.get_mut(node).unwrap();
                    instance.frame = instance.frame.min(animation.frames().len() - 1);
                    if instance.observed != Some(now) {
                        instance.observed = Some(now);
                        instance.advance(animation, now, self.active);
                    }
                    let deadline = instance.deadline(animation);
                    return (instance.frame, deadline);
                }
                let start = *self.started.entry(id).or_insert(now);
                let sample = animation.sample(now.saturating_duration_since(start));
                (
                    sample.frame,
                    sample.next_frame_at.map(|elapsed| start + elapsed),
                )
            }
        }
    }

    fn synchronize(
        &mut self,
        rt: &Runtime,
        images: &ImageAssets,
        other_bytes: u64,
        now: Instant,
        keep: &mut HashSet<ImageId>,
    ) -> Result<Vec<Upload>, ImageAssetError> {
        self.collect_visible(rt);
        let (admission, budget) = images.policy();
        let share = budget.gpu_bytes.saturating_sub(other_bytes) / self.visible.len().max(1) as u64;
        let released: Vec<_> = self
            .resident
            .keys()
            .filter(|id| !self.visible.contains_key(id) || !images.has_data(self.source_id(**id)))
            .copied()
            .collect();
        for id in released {
            self.release_gpu(id);
        }
        let sources: HashSet<_> = self.visible.keys().map(|id| self.source_id(*id)).collect();
        self.ceiling.retain(|source, _| sources.contains(source));
        let mut frames = Vec::new();
        let mut failure = None;
        let visible: Vec<_> = self.visible.keys().copied().collect();
        for id in visible {
            let source = self.source_id(id);
            let (extent, data) = images.snapshot(source);
            let wanted = extent.and_then(|extent| {
                let wanted = wanted_detail(&self.visible[&id], extent)?;
                Some(match admission {
                    Admission::Adaptive => {
                        affordable_detail(wanted, extent.source, share).unwrap_or(Detail::SMALLEST)
                    }
                    Admission::Strict => wanted
                        .max(Detail::STANDARD)
                        .min(self.ceiling.get(&source).copied().unwrap_or(Detail::FULL)),
                })
            });
            if admission == Admission::Adaptive
                && let (Some(resident), Some(detail), Some(extent)) =
                    (self.resident.get(&id), wanted, extent)
                && detail.fit(extent.source) == (resident.width, resident.height)
            {
                continue;
            }
            let Some(data) = data else {
                if !self.resident.contains_key(&id) {
                    images.revive(source, wanted.unwrap_or(Detail::STANDARD));
                } else if let Some(wanted) = wanted {
                    images.redetail(source, wanted);
                }
                continue;
            };
            let (index, _) = self.selected_frame(id, &data, images, now);
            let (width, height) = data.dimensions(index);
            let shown = Resident {
                frame: index,
                width,
                height,
            };
            if self.resident.get(&id) == Some(&shown) {
                if let Some(wanted) = wanted {
                    images.redetail(source, wanted);
                }
                continue;
            }
            let previous_bytes = self
                .resident
                .get(&id)
                .map_or(0, |resident| resident.bytes());
            let new_count = self.resident.len() + usize::from(!self.resident.contains_key(&id));
            let available = budget
                .gpu_bytes
                .saturating_sub(self.gpu_image_bytes().saturating_sub(previous_bytes))
                .saturating_sub(other_bytes);
            if admission == Admission::Adaptive
                && (shown.bytes() > share || self.resident.contains_key(&id))
                && let (Some(detail), Some(extent)) = (wanted, extent)
                && detail.fit(extent.source) != (width, height)
            {
                images.redetail(source, detail);
                continue;
            }
            if admission == Admission::Strict
                && (shown.bytes() > available || new_count > budget.gpu_images)
            {
                let smaller =
                    extent
                        .filter(|_| new_count <= budget.gpu_images)
                        .and_then(|extent| {
                            affordable_detail(
                                wanted.unwrap_or(Detail::STANDARD),
                                extent.source,
                                available,
                            )
                            .filter(|detail| detail.fit(extent.source) != extent.decoded)
                        });
                match smaller {
                    Some(detail) => {
                        self.ceiling.insert(source, detail);
                        images.redetail(source, detail);
                    }
                    None => {
                        images.fail(
                            source,
                            ImageAssetError::Upload("visible image GPU budget exceeded".into()),
                        );
                        self.release_gpu(id);
                        failure = Some(ImageAssetError::OverBudget);
                    }
                }
                continue;
            }
            let data = match self.playback.get(&id) {
                Some(playback) => Data::Still(Arc::clone(&playback.image)),
                None => data,
            };
            frames.push(Upload {
                layer: aqua_core::scene::media_layer(id),
                data,
                frame: index,
            });
            self.resident.insert(id, shown);
            match wanted.filter(|wanted| {
                extent.is_some_and(|extent| wanted.fit(extent.source) != extent.decoded)
            }) {
                Some(wanted) => images.redetail(source, wanted),
                None => images.retire(source),
            }
        }
        self.started.retain(|id, _| images.has_data(*id));
        keep.extend(self.visible.keys().map(|id| self.source_id(*id)));
        keep.extend(self.resident.keys().map(|id| self.source_id(*id)));
        match failure {
            Some(error) if frames.is_empty() => Err(error),
            _ => Ok(frames),
        }
    }
}

pub(super) type WindowKey = Option<AquaWindowId>;

const IMAGE_PLOT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

pub(super) enum Uploads {
    Now,
    Later,
}

pub(super) enum ImagePass<'a> {
    Wake {
        window: AquaWindowId,
    },
    Build {
        window: WindowKey,
        runtime: &'a mut Runtime,
        focused: bool,
        uploads: Uploads,
    },
    Upload {
        window: WindowKey,
        runtime: &'a Runtime,
    },
}

pub(super) struct ImageUpdates {
    pub(super) released: Vec<u64>,
    pub(super) uploads: Result<Vec<Upload>, ImageAssetError>,
}

impl ImageUpdates {
    pub(super) fn none() -> Self {
        Self {
            released: Vec::new(),
            uploads: Ok(Vec::new()),
        }
    }
}

pub(super) struct ImageFrames {
    pub(super) updates: ImageUpdates,
    pub(super) next: Next,
    pub(super) windows_to_wake: Vec<AquaWindowId>,
}

pub(super) struct ImageResidency {
    images: ImageAssets,
    _subscription: ImageSubscription,
    states: HashMap<WindowKey, ImageState>,
    plotted: Option<web_time::Instant>,
}

impl ImageResidency {
    pub(super) fn new(images: ImageAssets, wake: Wake) -> Self {
        let subscription = images.subscribe(wake);
        Self {
            images,
            _subscription: subscription,
            states: HashMap::new(),
            plotted: None,
        }
    }

    pub(super) fn images(&self) -> &ImageAssets {
        &self.images
    }

    pub(super) fn gpu_image_bytes(&self) -> u64 {
        self.states.values().map(ImageState::gpu_image_bytes).sum()
    }

    pub(super) fn synchronize(&mut self, pass: ImagePass<'_>, now: Instant) -> ImageFrames {
        match pass {
            ImagePass::Wake { window } => ImageFrames {
                updates: ImageUpdates::none(),
                next: Next::Idle,
                windows_to_wake: vec![window],
            },
            ImagePass::Build {
                window,
                runtime,
                focused,
                uploads,
            } => {
                let next = self.prepare(window, runtime, focused, now);
                let uploads = match uploads {
                    Uploads::Now => self.upload(window, runtime, now),
                    Uploads::Later => Ok(Vec::new()),
                };
                self.frames(window, uploads, next)
            }
            ImagePass::Upload { window, runtime } => {
                let uploads = self.upload(window, runtime, now);
                self.frames(window, uploads, Next::Idle)
            }
        }
    }

    pub(super) fn reload(&mut self, window: WindowKey, layers: &[u64]) {
        if let Some(state) = self.states.get_mut(&window) {
            layers
                .iter()
                .filter_map(|layer| aqua_core::scene::decode_layer(*layer))
                .filter(|(kind, _)| *kind == aqua_core::scene::LayerKind::Media)
                .for_each(|(_, raw)| {
                    state.resident.remove(&ImageId::from_raw(raw));
                });
        }
    }

    pub(super) fn pause(&mut self, window: WindowKey) {
        if let Some(state) = self.states.get_mut(&window) {
            state.active = false;
            for playback in state.playback.values_mut() {
                playback.pause();
            }
            for instance in state.preview_instances.values_mut() {
                instance.pause();
            }
        }
    }

    pub(super) fn forget(&mut self, window: WindowKey) {
        self.states.remove(&window);
    }

    fn frames(
        &mut self,
        window: WindowKey,
        uploads: Result<Vec<Upload>, ImageAssetError>,
        next: Next,
    ) -> ImageFrames {
        let released = std::mem::take(&mut self.states.entry(window).or_default().released);
        ImageFrames {
            updates: ImageUpdates { released, uploads },
            next,
            windows_to_wake: Vec::new(),
        }
    }

    fn prepare(
        &mut self,
        window: WindowKey,
        rt: &mut Runtime,
        focused: bool,
        now: Instant,
    ) -> Next {
        let Self { images, states, .. } = self;
        let reduced = matches!(
            rt.host().motion().reduced_motion(),
            aqua_ui::motion::ReducedMotion::Reduce
        );
        let state = states.entry(window).or_default();
        state.active = focused && !reduced;
        state.prepare_preview_instances(rt, images);
        state.collect_visible(rt);
        let visible: Vec<_> = state.visible.keys().copied().collect();
        let mut next: Option<Instant> = None;
        for id in visible {
            if let Some(data) = images.ready(state.source_id(id))
                && let (_, Some(deadline)) = state.selected_frame(id, &data, images, now)
            {
                next = Some(next.map_or(deadline, |old| old.min(deadline)));
            }
        }
        Next::due(next, now)
    }

    fn upload(
        &mut self,
        key: WindowKey,
        rt: &Runtime,
        now: Instant,
    ) -> Result<Vec<Upload>, ImageAssetError> {
        let other = self.other_bytes(key);
        let Self { images, states, .. } = self;
        let mut keep = HashSet::new();
        let frames = states
            .entry(key)
            .or_default()
            .synchronize(rt, images, other, now, &mut keep);
        states
            .iter()
            .filter(|(other_key, _)| **other_key != key)
            .for_each(|(_, state)| {
                keep.extend(state.visible.keys().map(|id| state.source_id(*id)));
                keep.extend(state.resident.keys().map(|id| state.source_id(*id)));
            });
        images.retire_idle(&keep, super::RETIRE_IDLE);
        self.plot_images();
        frames
    }

    fn other_bytes(&self, key: WindowKey) -> u64 {
        self.states
            .iter()
            .filter(|(other, _)| **other != key)
            .map(|(_, state)| state.gpu_image_bytes())
            .sum()
    }

    fn plot_images(&mut self) {
        let due = self
            .plotted
            .is_none_or(|at| at.elapsed() >= IMAGE_PLOT_INTERVAL);
        if !(due && crate::profile::plotting()) {
            return;
        }
        self.plotted = Some(web_time::Instant::now());
        let memory = self.images.memory();
        let resident = self
            .states
            .values()
            .flat_map(|state| state.resident.values());
        let (gpu_images, gpu_bytes) = resident.fold((0u64, 0u64), |(count, bytes), image| {
            (count + 1, bytes + image.bytes())
        });
        crate::profile::plot_bytes("images decoded", memory.decoded_bytes);
        crate::profile::plot_bytes("images encoded held", memory.encoded_bytes);
        crate::profile::plot_bytes("images encoded spilled", memory.spilled_bytes);
        crate::profile::plot_bytes("images spill file", memory.spill_file_bytes);
        crate::profile::plot_bytes("images pending", memory.pending_bytes as u64);
        crate::profile::plot_bytes("images gpu resident", gpu_bytes);
        crate::profile::plot_count("images live", memory.images as u64);
        crate::profile::plot_count("images retired", memory.retired as u64);
        crate::profile::plot_count("images spill failures", memory.spill_failures);
        crate::profile::plot_count("images spill denied", memory.spill_denied);
        crate::profile::plot_count("images gpu resident count", gpu_images);
    }
}
