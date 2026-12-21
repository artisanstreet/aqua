use std::collections::{HashMap, HashSet};

use aqua_core::geometry::{CornerRadii, Insets};
use aqua_core::id::RawId;
use aqua_core::{DisplayItem, Hsla, NodeId, Point, Rect, Transform2D};
use aqua_motion::{Binding, MotionCommand, MotionKind, MotionValue, Seconds, TrackId};
use aqua_protocol::{RenderCommand, SceneDiff};

const SHIFT_OPEN: NodeId = NodeId::from_raw(RawId {
    index: 0,
    generation: u32::MAX,
});
const SHIFT_CLOSE: NodeId = NodeId::from_raw(RawId {
    index: 0,
    generation: u32::MAX - 1,
});

fn blank() -> DisplayItem {
    DisplayItem::HslaBorder {
        bounds: Rect::ZERO,
        corners: CornerRadii::default(),
        widths: Insets::default(),
        color: Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.0,
            a: 0.0,
        },
        dashed: false,
    }
}

#[must_use]
pub fn snapped(ink: Rect, scale: f32) -> Rect {
    Rect::from_edges(
        (ink.x * scale).floor() / scale,
        (ink.y * scale).floor() / scale,
        (ink.right() * scale).ceil() / scale,
        (ink.bottom() * scale).ceil() / scale,
    )
}

#[derive(Debug, Default)]
pub struct Mirror {
    origin: Option<Point>,
    sent: HashMap<NodeId, DisplayItem>,
    order: Vec<NodeId>,
}

impl Mirror {
    #[must_use]
    pub fn shows(&self, node: NodeId) -> bool {
        self.sent.contains_key(&node)
    }

    pub fn diff(&mut self, origin: Point, items: Vec<(NodeId, DisplayItem)>) -> SceneDiff {
        let mut diff = SceneDiff::default();
        if self.origin != Some(origin) {
            diff.upserts.push((
                SHIFT_OPEN,
                DisplayItem::PushTransform(Transform2D::translate(-origin.x, -origin.y)),
            ));
            if self.origin.is_none() {
                diff.upserts.push((SHIFT_CLOSE, DisplayItem::PopTransform));
            }
            self.origin = Some(origin);
        }
        let order: Vec<NodeId> = items.iter().map(|(node, _)| *node).collect();
        let reordered = self.sent.is_empty() || order != self.order;
        if reordered {
            let live: HashSet<NodeId> = order.iter().copied().collect();
            self.sent.retain(|node, _| live.contains(node));
            diff.order = Some(
                std::iter::once(SHIFT_OPEN)
                    .chain(order.iter().copied())
                    .chain(std::iter::once(SHIFT_CLOSE))
                    .collect(),
            );
            self.order = order;
        }
        for (node, item) in items {
            if self.sent.get(&node) != Some(&item) {
                diff.upserts.push((node, item.clone()));
                self.sent.insert(node, item);
            }
        }
        diff
    }
}

#[derive(Debug, Default)]
pub struct Withheld {
    nodes: HashSet<NodeId>,
}

impl Withheld {
    pub fn filter(
        &mut self,
        wanted: HashSet<NodeId>,
        mut commands: Vec<RenderCommand>,
        restore: impl Fn(NodeId) -> Option<DisplayItem>,
    ) -> Vec<RenderCommand> {
        let previous = std::mem::replace(&mut self.nodes, wanted);
        let mut changes: Vec<(NodeId, DisplayItem)> = self
            .nodes
            .difference(&previous)
            .map(|node| (*node, blank()))
            .collect();
        changes.extend(
            previous
                .difference(&self.nodes)
                .filter_map(|node| Some((*node, restore(*node)?))),
        );
        if !self.nodes.is_empty() {
            for command in &mut commands {
                if let RenderCommand::Scene(diff) = command {
                    diff.upserts.retain(|(node, _)| !self.nodes.contains(node));
                    diff.fills.retain(|patch| !self.nodes.contains(&patch.node));
                    for batch in &mut diff.srgba_fills {
                        batch.retain_mut(|patch| !self.nodes.contains(&patch.node));
                    }
                }
            }
        }
        if !changes.is_empty() {
            match commands.iter_mut().find_map(|command| match command {
                RenderCommand::Scene(diff) => Some(diff),
                RenderCommand::Motion(_) | RenderCommand::Viewport { .. } => None,
            }) {
                Some(diff) => diff.upserts.extend(changes),
                None => commands.push(RenderCommand::Scene(SceneDiff {
                    upserts: changes,
                    ..SceneDiff::default()
                })),
            }
        }
        commands
    }
}

#[derive(Debug, Clone, Copy)]
struct Target {
    generation: u32,
    to: MotionValue,
    kind: MotionKind,
    at: Seconds,
}

#[derive(Debug)]
struct Track {
    from: MotionValue,
    kind: MotionKind,
    at: Seconds,
    target: Option<Target>,
    bindings: Vec<(Binding, f32)>,
}

impl Track {
    fn retarget(&mut self, target: Target, delta: Option<MotionValue>) {
        if let Some(previous) = self.target.take() {
            self.from = previous.to;
        }
        if let Some(moved) = delta.and_then(|delta| self.from.offset_by(&delta)) {
            self.from = moved;
        }
        self.target = Some(target);
    }

    fn rest(&mut self) {
        if let Some(target) = self.target.take() {
            self.from = target.to;
        }
    }

    fn replay(&self, track: TrackId) -> impl Iterator<Item = MotionCommand> + '_ {
        std::iter::once(MotionCommand::Spawn {
            track,
            binding: None,
            initial: self.from,
            kind: self.kind,
            at: self.at,
        })
        .chain(self.target.map(|target| MotionCommand::SetTarget {
            track,
            generation: target.generation,
            to: target.to,
            kind: target.kind,
            at: target.at,
        }))
        .chain(
            self.bindings
                .iter()
                .map(move |(binding, shift)| MotionCommand::Bind {
                    track,
                    binding: *binding,
                    shift: *shift,
                }),
        )
    }
}

fn track_of(command: &MotionCommand) -> Option<TrackId> {
    match command {
        MotionCommand::Spawn { track, .. }
        | MotionCommand::SetTarget { track, .. }
        | MotionCommand::Shift { track, .. }
        | MotionCommand::Cancel { track }
        | MotionCommand::Finish { track }
        | MotionCommand::Remove { track }
        | MotionCommand::Bind { track, .. }
        | MotionCommand::Unbind { track } => Some(*track),
        MotionCommand::SetReduced { .. } => None,
    }
}

#[derive(Debug, Default)]
pub struct MotionLedger {
    tracks: HashMap<TrackId, Track>,
}

impl MotionLedger {
    pub fn observe(&mut self, command: &MotionCommand) {
        match *command {
            MotionCommand::Spawn {
                track,
                binding,
                initial,
                kind,
                at,
            } => {
                self.tracks.insert(
                    track,
                    Track {
                        from: initial,
                        kind,
                        at,
                        target: None,
                        bindings: binding.map(|binding| (binding, 0.0)).into_iter().collect(),
                    },
                );
            }
            MotionCommand::Remove { track } => {
                self.tracks.remove(&track);
            }
            MotionCommand::SetReduced { .. } => {}
            MotionCommand::SetTarget {
                track,
                generation,
                to,
                kind,
                at,
            } => self.with(track, |known| {
                known.retarget(
                    Target {
                        generation,
                        to,
                        kind,
                        at,
                    },
                    None,
                );
            }),
            MotionCommand::Shift {
                track,
                generation,
                delta,
                to,
                kind,
                at,
            } => self.with(track, |known| {
                known.retarget(
                    Target {
                        generation,
                        to,
                        kind,
                        at,
                    },
                    Some(delta),
                );
            }),
            MotionCommand::Cancel { track } | MotionCommand::Finish { track } => {
                self.with(track, Track::rest);
            }
            MotionCommand::Bind {
                track,
                binding,
                shift,
            } => self.with(track, |known| {
                known.bindings.retain(|(bound, _)| *bound != binding);
                known.bindings.push((binding, shift));
            }),
            MotionCommand::Unbind { track } => self.with(track, |known| known.bindings.clear()),
        }
    }

    fn with(&mut self, track: TrackId, change: impl FnOnce(&mut Track)) {
        if let Some(known) = self.tracks.get_mut(&track) {
            change(known);
        }
    }

    pub fn commands_for(
        &self,
        followed: &mut HashSet<TrackId>,
        shows: impl Fn(NodeId) -> bool,
        batch: &[MotionCommand],
    ) -> Vec<MotionCommand> {
        let mut commands: Vec<MotionCommand> = batch
            .iter()
            .filter(|command| track_of(command).is_none_or(|track| followed.contains(&track)))
            .copied()
            .collect();
        followed.retain(|track| self.tracks.contains_key(track));
        for (track, known) in &self.tracks {
            if !followed.contains(track)
                && known
                    .bindings
                    .iter()
                    .any(|(binding, _)| shows(binding.node))
            {
                followed.insert(*track);
                commands.extend(known.replay(*track));
            }
        }
        commands
    }
}
