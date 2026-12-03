use std::collections::HashMap;

use aqua_core::geometry::Transform2D;
use aqua_core::hash::FastMap;
use aqua_core::{DisplayItem, Rect};
use aqua_scene::{Scene, TextExtent};
use aqua_transport::LayerKey;

use super::damage::transformed;

const REACH_MARGIN: f32 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Scope {
    Transform,
    PlainClip,
    Rounded { rect: Rect, radius: f32 },
    Opacity(f32),
    Blur,
}

impl Scope {
    fn kind(self) -> u8 {
        match self {
            Scope::Transform => 0,
            Scope::PlainClip | Scope::Rounded { .. } => 1,
            Scope::Opacity(_) => 2,
            Scope::Blur => 3,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Pulse {
    Outside,
    Collecting {
        key: LayerKey,
        reach: Option<Rect>,
        opacity: f32,
        rounded: usize,
    },
    Rejected,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Verdict {
    Lifted,
    Empty,
    Enclosed(Vec<Scope>),
    Corner(Rect),
    Holds(usize),
    Covered(usize),
}

pub(super) fn layer_key(id: aqua_core::NodeId) -> LayerKey {
    let raw = id.raw();
    LayerKey {
        index: raw.index,
        generation: raw.generation,
    }
}

pub(super) struct Lift {
    pub lifted: HashMap<LayerKey, f32>,
    pub verdicts: Vec<(LayerKey, Verdict)>,
}

struct Walk {
    worlds: Vec<Transform2D>,
    scopes: Vec<Scope>,
    pulse: Pulse,
    closed: Vec<(LayerKey, Rect, f32)>,
    verdicts: Vec<(LayerKey, Verdict)>,
}

impl Walk {
    fn world(&self) -> Transform2D {
        self.worlds.last().copied().unwrap_or(Transform2D::IDENTITY)
    }

    fn place(&self, rect: Rect) -> Rect {
        transformed(rect, self.world())
    }

    fn eligible(&self) -> bool {
        let world = self.world();
        let translation = world.a == 1.0 && world.d == 1.0 && world.b == 0.0 && world.c == 0.0;
        translation
            && self.scopes.iter().all(|scope| {
                matches!(
                    scope,
                    Scope::Transform | Scope::PlainClip | Scope::Rounded { .. } | Scope::Opacity(_)
                )
            })
    }

    fn opacity(&self) -> f32 {
        self.scopes
            .iter()
            .map(|scope| match scope {
                Scope::Opacity(opacity) => opacity.clamp(0.0, 1.0),
                _ => 1.0,
            })
            .product()
    }

    fn corner(&self, reach: Rect, rounded: usize) -> Option<Rect> {
        self.scopes
            .iter()
            .filter_map(|scope| match scope {
                Scope::Rounded { rect, radius } => Some((*rect, *radius)),
                _ => None,
            })
            .take(rounded)
            .find(|(rect, radius)| !clear_of_corners(reach, *rect, *radius))
            .map(|(rect, _)| rect)
    }

    fn open(&mut self, scope: Scope) {
        self.scopes.push(scope);
    }

    fn close(&mut self, kind: u8) {
        if self.scopes.last().is_some_and(|scope| scope.kind() == kind) {
            let scope = self.scopes.pop();
            if scope == Some(Scope::Transform) {
                self.worlds.pop();
            }
        }
    }

    fn cover(&mut self, painted: Rect, position: usize) {
        let verdicts = &mut self.verdicts;
        self.closed.retain(|(key, reach, _)| {
            let clear = painted.intersect(*reach).is_empty();
            if !clear {
                verdicts.push((*key, Verdict::Covered(position)));
            }
            clear
        });
    }
}

fn clear_of_corners(reach: Rect, rect: Rect, radius: f32) -> bool {
    let inside = reach.x >= rect.x
        && reach.y >= rect.y
        && reach.right() <= rect.right()
        && reach.bottom() <= rect.bottom();
    let between_columns = reach.x >= rect.x + radius && reach.right() <= rect.right() - radius;
    let between_rows = reach.y >= rect.y + radius && reach.bottom() <= rect.bottom() - radius;
    inside && (between_columns || between_rows)
}

fn painted_bounds(
    item: &DisplayItem,
    ink: &mut dyn FnMut() -> FastMap<u64, Option<TextExtent>>,
    extents: &mut Option<FastMap<u64, Option<TextExtent>>>,
) -> Option<Rect> {
    match item {
        DisplayItem::Text { at, run, .. } => {
            let extents = extents.get_or_insert_with(&mut *ink);
            let origin = Rect::from_origin_size(
                aqua_core::geometry::Point::new(at[0], at[1]),
                aqua_core::geometry::Size::ZERO,
            );
            Some(
                extents
                    .get(&run.id)
                    .copied()
                    .flatten()
                    .map_or(origin, |extent| extent.placed(*at)),
            )
        }
        DisplayItem::SvgMask { bounds, .. } | DisplayItem::TransformedSvg { bounds, .. } => {
            Some(*bounds)
        }
        DisplayItem::PushClip { .. }
        | DisplayItem::PushRoundedClip { .. }
        | DisplayItem::PushContentMask { .. }
        | DisplayItem::PushContentBlur { .. } => None,
        other => other.bounds(),
    }
}

pub(super) fn liftable_pulses(
    scene: &Scene,
    ink: &mut dyn FnMut() -> FastMap<u64, Option<TextExtent>>,
) -> Lift {
    let mut walk = Walk {
        worlds: Vec::new(),
        scopes: Vec::new(),
        pulse: Pulse::Outside,
        closed: Vec::new(),
        verdicts: Vec::new(),
    };
    let mut extents = None;
    for (position, (id, item)) in scene.ordered().enumerate() {
        let key = layer_key(id);
        match (walk.pulse, item) {
            (Pulse::Outside, DisplayItem::PushQuadPulse(_)) => {
                walk.pulse = match walk.eligible() {
                    true => Pulse::Collecting {
                        key,
                        reach: None,
                        opacity: walk.opacity(),
                        rounded: walk
                            .scopes
                            .iter()
                            .filter(|scope| matches!(scope, Scope::Rounded { .. }))
                            .count(),
                    },
                    false => {
                        walk.verdicts
                            .push((key, Verdict::Enclosed(walk.scopes.clone())));
                        Pulse::Rejected
                    }
                };
                continue;
            }
            (
                Pulse::Collecting {
                    key,
                    reach,
                    opacity,
                    rounded,
                },
                DisplayItem::PopQuadPulse,
            ) => {
                walk.pulse = Pulse::Outside;
                match reach.map(|reach| (reach, walk.corner(reach, rounded))) {
                    Some((reach, None)) => walk.closed.push((key, reach, opacity)),
                    Some((_, Some(rect))) => walk.verdicts.push((key, Verdict::Corner(rect))),
                    None => walk.verdicts.push((key, Verdict::Empty)),
                }
                continue;
            }
            (Pulse::Rejected, DisplayItem::PopQuadPulse) => {
                walk.pulse = Pulse::Outside;
                continue;
            }
            (
                Pulse::Collecting {
                    key,
                    reach,
                    opacity,
                    rounded,
                },
                DisplayItem::Quad { bounds, .. }
                | DisplayItem::BackgroundPaint { bounds, .. }
                | DisplayItem::HslaBorder { bounds, .. },
            ) => {
                let placed = walk.place(*bounds).inflate(REACH_MARGIN);
                walk.pulse = Pulse::Collecting {
                    key,
                    reach: Some(reach.map_or(placed, |reach| reach.union(placed))),
                    opacity,
                    rounded,
                };
                continue;
            }
            (Pulse::Collecting { key, .. }, _) => {
                walk.verdicts.push((key, Verdict::Holds(position)));
                walk.pulse = Pulse::Rejected;
            }
            _ => {}
        }
        match item {
            DisplayItem::PushTransform(local) => {
                walk.worlds.push(local.then(walk.world()));
                walk.open(Scope::Transform);
            }
            DisplayItem::PopTransform => walk.close(Scope::Transform.kind()),
            DisplayItem::PushClip { bounds, radius } => walk.open(match *radius > 0.0 {
                true => Scope::Rounded {
                    rect: walk.place(*bounds),
                    radius: *radius,
                },
                false => Scope::PlainClip,
            }),
            DisplayItem::PushRoundedClip { bounds, corners } => walk.open(Scope::Rounded {
                rect: walk.place(*bounds),
                radius: corners
                    .top_left
                    .max(corners.top_right)
                    .max(corners.bottom_right)
                    .max(corners.bottom_left),
            }),
            DisplayItem::PushContentMask { .. } => walk.open(Scope::PlainClip),
            DisplayItem::PopClip => walk.close(Scope::PlainClip.kind()),
            DisplayItem::PushOpacity(opacity) => walk.open(Scope::Opacity(*opacity)),
            DisplayItem::PopOpacity => walk.close(Scope::Opacity(1.0).kind()),
            DisplayItem::PushContentBlur { .. } => walk.open(Scope::Blur),
            DisplayItem::PopContentBlur => walk.close(Scope::Blur.kind()),
            _ => {}
        }
        if walk.closed.is_empty() {
            continue;
        }
        if let Some(bounds) = painted_bounds(item, ink, &mut extents) {
            let painted = walk.place(bounds);
            walk.cover(painted, position);
        }
    }
    let lifted = walk
        .closed
        .iter()
        .map(|(key, _, opacity)| (*key, *opacity))
        .collect();
    walk.verdicts
        .extend(walk.closed.into_iter().map(|(key, _, _)| (key, Verdict::Lifted)));
    Lift {
        lifted,
        verdicts: walk.verdicts,
    }
}
