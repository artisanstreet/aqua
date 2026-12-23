use std::collections::{HashMap, HashSet};

use aqua_core::{DisplayItem, NodeId, Point, Transform2D};
use aqua_motion::{Binding, MotionCommand, MotionValue, Property, TrackId, TrackSet};
use aqua_protocol::{RenderCommand, RenderEvent};
use aqua_ui::{
    motion::{runtime::MotionRuntime, ReducedMotion},
    overlay::OverlayId,
    overlay_host::PopupMotion,
    tree::{MotionPresentation, NodeKind},
};

use super::frame::SceneKey;
use super::Runtime;
use crate::render::scroll::ScrollGlides;

const OPACITY_SLOT: u8 = 0;
const TRANSLATE_SLOT: u8 = 1;

fn slot_of(property: Property) -> Option<u8> {
    match property {
        Property::Opacity => Some(OPACITY_SLOT),
        Property::Translate => Some(TRANSLATE_SLOT),
        _ => None,
    }
}

fn group_open(property: Property, from: MotionValue) -> Option<DisplayItem> {
    match (property, from) {
        (Property::Opacity, MotionValue::Scalar(opacity)) => {
            Some(DisplayItem::PushOpacity(opacity))
        }
        (Property::Translate, MotionValue::Pair(x, y)) => {
            Some(DisplayItem::PushTransform(Transform2D::translate(x, y)))
        }
        _ => None,
    }
}

fn group_close(property: Property) -> Option<DisplayItem> {
    match property {
        Property::Opacity => Some(DisplayItem::PopOpacity),
        Property::Translate => Some(DisplayItem::PopTransform),
        _ => None,
    }
}

fn opens_clip(item: &DisplayItem) -> bool {
    matches!(
        item,
        DisplayItem::PushClip { .. }
            | DisplayItem::PushRoundedClip { .. }
            | DisplayItem::PushPathClip { .. }
            | DisplayItem::PushContentMask { .. }
    )
}

fn widest(widths: &aqua_core::Insets) -> f32 {
    widths
        .left
        .max(widths.top)
        .max(widths.right)
        .max(widths.bottom)
}

fn accepts_motion(item: &DisplayItem, property: Property) -> bool {
    match (item, property) {
        (DisplayItem::PushOpacity(_), Property::Opacity)
        | (DisplayItem::PushTransform(_), Property::Translate)
        | (DisplayItem::Text { .. }, Property::TextColor)
        | (
            DisplayItem::BackgroundPaint {
                background: aqua_core::BackgroundPaint::Solid(_),
                ..
            },
            Property::Fill,
        )
        | (DisplayItem::HslaBorder { .. }, Property::BorderColor)
        | (
            DisplayItem::Rect { .. }
            | DisplayItem::Quad { .. }
            | DisplayItem::Shadow { .. }
            | DisplayItem::HslaShadow { .. }
            | DisplayItem::BackgroundPaint { .. }
            | DisplayItem::HslaBorder { .. },
            Property::Edge(_),
        ) => true,
        (
            DisplayItem::Rect {
                fill,
                border_width,
                shadow,
                ..
            },
            Property::Fill,
        ) => !(shadow.is_some() && fill.alpha <= 0.0 && *border_width <= 0.0),
        (DisplayItem::Rect { border_width, .. }, Property::BorderColor) => *border_width > 0.0,
        (DisplayItem::Quad { border_widths, .. }, Property::Fill | Property::BorderColor) => {
            (widest(border_widths) > 0.0) == matches!(property, Property::BorderColor)
        }
        _ => false,
    }
}

#[derive(Default)]
pub(super) struct MotionState {
    pub(super) glides: ScrollGlides,
    pub(super) presented_tracks: TrackSet,
    pub(super) runtime: MotionRuntime,
    seen: Option<(u64, u64, u32, u32)>,
    sent: HashMap<TrackId, Vec<(NodeId, f32)>>,
}

impl Runtime {
    pub fn set_motion_policy(&mut self, reduced: bool) {
        let mode = if reduced {
            ReducedMotion::Reduce
        } else {
            ReducedMotion::Full
        };
        self.host.set_reduced_motion(mode, 0.0);
    }

    pub fn apply_startup_motion_policy(&mut self, reduced: bool) {
        self.set_motion_policy(reduced);
    }

    pub(super) fn reconcile_motion(&mut self) {
        let key = (
            self.tree.content_version(),
            self.tree.layout_version(),
            self.viewport.w.to_bits(),
            self.viewport.h.to_bits(),
        );
        if self.motion.seen == Some(key) {
            return;
        }
        if !self.tree.has_motion_specs() && !self.motion.runtime.is_active() {
            self.motion.runtime.seed();
            return;
        }
        let now = self.clock;
        self.motion
            .runtime
            .reconcile(self.host.tracks_mut(), &self.tree, now);
        let groups = self.motion.runtime.groups(&self.tree);
        self.tree.set_motion_groups(groups);
        self.motion.seen = Some((
            self.tree.content_version(),
            self.tree.layout_version(),
            self.viewport.w.to_bits(),
            self.viewport.h.to_bits(),
        ));
    }

    pub fn set_motion_theme(&mut self, theme: aqua_ui::motion::MotionTheme) {
        let now = self.clock;
        self.motion
            .runtime
            .set_theme(self.host.tracks_mut(), theme, now);
    }

    fn scene_targets(&self, binding: Binding) -> Vec<(NodeId, f32)> {
        let mut targets = Vec::new();
        if let Some(slots) = self.fragments.slots.get(&binding.node) {
            for &index in slots {
                let (key, item) = &self.frame.cached_scene[index];
                if matches!(key, SceneKey::Tree { .. }) && accepts_motion(item, binding.property) {
                    if let Some(&scene) = self.frame.scene_map.get(key) {
                        targets.push((scene, 0.0));
                    }
                    if !matches!(binding.property, Property::Edge(_)) {
                        break;
                    }
                }
            }
        }
        targets
    }

    fn route_motion(&mut self, drained: Vec<MotionCommand>) -> Vec<MotionCommand> {
        let owned: HashMap<TrackId, Binding> = self.motion.runtime.bindings().into_iter().collect();
        let mut out = Vec::with_capacity(drained.len());
        for command in drained {
            match command {
                MotionCommand::Spawn {
                    track,
                    binding: Some(_),
                    initial,
                    kind,
                    at,
                } if owned.contains_key(&track) => out.push(MotionCommand::Spawn {
                    track,
                    binding: None,
                    initial,
                    kind,
                    at,
                }),
                MotionCommand::Remove { track } => {
                    self.motion.sent.remove(&track);
                    out.push(command);
                }
                other => out.push(other),
            }
        }
        for (track, binding) in owned {
            let desired = self.scene_targets(binding);
            let previous = self.motion.sent.get(&track);
            if previous == Some(&desired) || (previous.is_none() && desired.is_empty()) {
                continue;
            }
            if previous.is_some_and(|sent| !sent.is_empty()) {
                out.push(MotionCommand::Unbind { track });
            }
            for (scene, shift) in &desired {
                out.push(MotionCommand::Bind {
                    track,
                    binding: Binding {
                        node: *scene,
                        property: binding.property,
                    },
                    shift: *shift,
                });
            }
            self.motion.sent.insert(track, desired);
        }
        out
    }

    pub fn animate_popup(&mut self, overlay: OverlayId, motion: PopupMotion) -> bool {
        let animated = self.host.animate_popup(overlay, motion, self.clock);
        if animated {
            self.frame.cached_version = None;
        }
        animated
    }

    pub(super) fn wrap_motion_groups(
        &self,
        items: Vec<(SceneKey, DisplayItem)>,
    ) -> Vec<(SceneKey, DisplayItem)> {
        let wraps: Vec<(NodeId, Property, MotionValue)> = self
            .host
            .popup_wraps()
            .filter(|(_, property, _)| slot_of(*property).is_some())
            .collect();
        let scroll_node = |key: SceneKey| {
            matches!(key, SceneKey::Tree { .. })
                && self
                    .tree
                    .get(key.node())
                    .is_some_and(|record| matches!(record.kind, NodeKind::Scroll(_)))
        };
        let scroll_clips = items
            .iter()
            .filter(|(key, item)| opens_clip(item) && scroll_node(*key))
            .count();
        if wraps.is_empty() && scroll_clips == 0 {
            return items;
        }
        let mut out = Vec::with_capacity(items.len() + 2 * (wraps.len() + scroll_clips));
        let mut scrolls_open: HashSet<NodeId> = HashSet::new();
        let mut scrolls_done: HashSet<NodeId> = HashSet::new();
        let mut portal: Option<NodeId> = None;
        let mut roots: std::collections::HashMap<NodeId, Option<NodeId>> =
            std::collections::HashMap::new();
        let close_portal = |out: &mut Vec<(SceneKey, DisplayItem)>, root: NodeId| {
            for (_, property, _) in wraps.iter().rev().filter(|(r, ..)| *r == root) {
                if let (Some(slot), Some(item)) = (slot_of(*property), group_close(*property)) {
                    out.push((SceneKey::PortalEnd { node: root, slot }, item));
                }
            }
        };
        for (key, item) in items {
            let node = key.node();
            let root = match wraps.is_empty() {
                true => None,
                false => *roots.entry(node).or_insert_with(|| self.portal_root(node)),
            };
            if matches!(key, SceneKey::Tree { .. } | SceneKey::ScrollOffset { .. })
                && root != portal
            {
                if let Some(previous) = portal.take() {
                    close_portal(&mut out, previous);
                }
                portal = root;
                if let Some(root) = root {
                    for (_, property, from) in wraps.iter().filter(|(r, ..)| *r == root) {
                        if let (Some(slot), Some(open)) =
                            (slot_of(*property), group_open(*property, *from))
                        {
                            out.push((SceneKey::PortalStart { node: root, slot }, open));
                        }
                    }
                }
            }
            match (scroll_node(key), &item) {
                (true, item)
                    if opens_clip(item)
                        && !scrolls_done.contains(&node)
                        && !scrolls_open.contains(&node) =>
                {
                    scrolls_open.insert(node);
                    out.push((key, item.clone()));
                    out.push((
                        SceneKey::ScrollContentStart { node },
                        DisplayItem::PushTransform(Transform2D::IDENTITY),
                    ));
                }
                (true, DisplayItem::PopClip) if scrolls_open.remove(&node) => {
                    scrolls_done.insert(node);
                    out.push((
                        SceneKey::ScrollContentEnd { node },
                        DisplayItem::PopTransform,
                    ));
                    out.push((key, item));
                }
                _ => out.push((key, item)),
            }
        }
        if let Some(last) = portal {
            close_portal(&mut out, last);
        }
        out
    }

    pub(super) fn portal_root(&self, node: NodeId) -> Option<NodeId> {
        let mut current = Some(node);
        while let Some(id) = current {
            if self.tree.is_portal(id) {
                return Some(id);
            }
            current = self.tree.get(id).and_then(|record| record.parent);
        }
        None
    }

    pub(super) fn motion_commands(&mut self) -> Vec<RenderCommand> {
        let now = self.clock;
        let wanted = self.host.motion().reduced_motion();
        if self.host.tracks().reduced_motion() != wanted {
            self.host.tracks_mut().set_reduced_motion(wanted, now);
        }
        let scene_map = &self.frame.scene_map;
        let tree = &self.tree;
        self.host.bind_popup_tracks(now, |root, property| {
            let slot = slot_of(property)?;
            scene_map
                .get(&SceneKey::PortalStart { node: root, slot })
                .copied()
        });
        let tracks = self.host.tracks_mut();
        self.motion.glides.flush(
            tracks,
            now,
            |node| {
                scene_map
                    .get(&SceneKey::ScrollContentStart { node })
                    .copied()
            },
            |node| tree.get(node).is_some(),
        );
        let drained = self.host.tracks_mut().drain_commands();
        for command in &drained {
            self.motion.presented_tracks.apply(*command);
        }
        self.route_motion(drained)
            .into_iter()
            .map(RenderCommand::Motion)
            .collect()
    }

    pub(super) fn present_motion(&mut self) {
        let mut sampled = aqua_motion::Sampled::default();
        self.motion
            .presented_tracks
            .sample_into(self.clock, &mut sampled);
        let tracks = &self.motion.presented_tracks;
        let pair = |track: TrackId| match tracks.value(track) {
            Some(MotionValue::Pair(x, y)) => Some(Point::new(x, y)),
            _ => None,
        };
        let bindings = self.motion.runtime.bindings();
        let transparent = bindings
            .iter()
            .map(|(track, binding)| (binding.node, binding.property, *track))
            .chain(self.host.popup_tracks())
            .filter_map(|(node, property, track)| {
                (property == Property::Opacity
                    && matches!(tracks.value(track), Some(MotionValue::Scalar(alpha)) if alpha <= 0.0))
                .then_some(node)
            })
            .collect();
        let translations = bindings
            .into_iter()
            .filter(|(_, binding)| binding.property == Property::Translate)
            .filter_map(|(track, binding)| Some((binding.node, pair(track)?)))
            .collect();
        let layers = self
            .host
            .popup_tracks()
            .filter(|(_, property, _)| *property == Property::Translate)
            .filter_map(|(root, _, track)| Some((root, pair(track)?)))
            .collect();
        let content_shifts = self
            .motion
            .glides
            .shifts(|track| tracks.value(track))
            .into_iter()
            .filter(|(_, shift)| *shift != Point::ZERO)
            .collect();
        self.tree.present_motion(MotionPresentation {
            layers,
            translations,
            content_shifts,
            transparent,
        });
    }

    pub(super) fn deliver_motion_event(&mut self, event: &RenderEvent) -> bool {
        match event {
            RenderEvent::Motion(motion) => {
                self.host.tracks_mut().handle(*motion);
                let rows = !self
                    .motion
                    .runtime
                    .handle(self.host.tracks_mut(), &mut self.tree, *motion)
                    .is_empty();
                let popups = self.host.finish_popup_exits(&mut self.tree);
                rows || popups
            }
            _ => false,
        }
    }
}
