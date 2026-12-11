use std::collections::HashMap;

use aqua_core::geometry::{Point, Transform2D};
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
    Path,
    Opacity(f32),
    Blur,
    Spin,
}

impl Scope {
    fn kind(self) -> u8 {
        match self {
            Scope::Transform => 0,
            Scope::PlainClip | Scope::Rounded { .. } | Scope::Path => 1,
            Scope::Opacity(_) => 2,
            Scope::Blur => 3,
            Scope::Spin => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Motion {
    Pulse,
    Spin { center: Point },
}

impl Motion {
    fn of_push(item: &DisplayItem) -> Option<Motion> {
        match item {
            DisplayItem::PushQuadPulse(_) => Some(Motion::Pulse),
            DisplayItem::PushSpin(spin) => Some(Motion::Spin {
                center: spin.center,
            }),
            _ => None,
        }
    }

    fn closed_by(self, item: &DisplayItem) -> bool {
        matches!(
            (self, item),
            (Motion::Pulse, DisplayItem::PopQuadPulse)
                | (Motion::Spin { .. }, DisplayItem::PopSpin)
        )
    }

    fn reach(self, painted: Rect) -> Rect {
        match self {
            Motion::Pulse => painted,
            Motion::Spin { center } => swept(painted, center),
        }
    }

    fn holds(self, item: &DisplayItem) -> bool {
        let boxed = matches!(
            item,
            DisplayItem::Quad { .. }
                | DisplayItem::BackgroundPaint { .. }
                | DisplayItem::HslaBorder { .. }
        );
        let drawn = matches!(
            item,
            DisplayItem::SvgMask { .. }
                | DisplayItem::TransformedSvg { .. }
                | DisplayItem::Vector { .. }
                | DisplayItem::VectorPath { .. }
        );
        match self {
            Motion::Pulse => boxed,
            Motion::Spin { .. } => boxed || drawn,
        }
    }
}

pub(super) fn swept(painted: Rect, center: Point) -> Rect {
    let radius = [
        Point::new(painted.x, painted.y),
        Point::new(painted.right(), painted.y),
        Point::new(painted.x, painted.bottom()),
        Point::new(painted.right(), painted.bottom()),
    ]
    .into_iter()
    .map(|corner| (corner.x - center.x).hypot(corner.y - center.y))
    .fold(0.0_f32, f32::max);
    Rect {
        x: center.x - radius,
        y: center.y - radius,
        w: radius * 2.0,
        h: radius * 2.0,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Inner {
    translations: usize,
    opacities: usize,
}

#[derive(Clone, Copy, Debug)]
enum Pulse {
    Outside,
    Collecting {
        key: LayerKey,
        motion: Motion,
        reach: Option<Rect>,
        opacity: f32,
        rounded: usize,
        inner: Inner,
    },
    Rejected(Motion),
}

impl Pulse {
    fn nest(&mut self, change: impl FnOnce(&mut Inner)) {
        match self {
            Pulse::Collecting { inner, .. } => change(inner),
            Pulse::Outside | Pulse::Rejected(_) => {
                unreachable!("only a collecting pulse opens inner scopes")
            }
        }
    }
}

fn is_translation(local: &Transform2D) -> bool {
    local.a == 1.0 && local.d == 1.0 && local.b == 0.0 && local.c == 0.0
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Lifted {
    pub opacity: f32,
    pub reach: Rect,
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
    pub lifted: HashMap<LayerKey, Lifted>,
    pub verdicts: Vec<(LayerKey, Verdict)>,
}

struct Walk {
    worlds: Vec<Transform2D>,
    scopes: Vec<Scope>,
    pulse: Pulse,
    closed: Vec<(LayerKey, Lifted)>,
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

    fn start(&mut self, key: LayerKey, motion: Motion) -> Pulse {
        let motion = match motion {
            Motion::Spin { center } => Motion::Spin {
                center: self.world().apply(center),
            },
            Motion::Pulse => Motion::Pulse,
        };
        match self.eligible() {
            true => Pulse::Collecting {
                key,
                motion,
                reach: None,
                opacity: self.opacity(),
                rounded: self
                    .scopes
                    .iter()
                    .filter(|scope| matches!(scope, Scope::Rounded { .. }))
                    .count(),
                inner: Inner::default(),
            },
            false => {
                self.verdicts
                    .push((key, Verdict::Enclosed(self.scopes.clone())));
                Pulse::Rejected(motion)
            }
        }
    }

    fn finish(
        &mut self,
        key: LayerKey,
        motion: Motion,
        reach: Option<Rect>,
        opacity: f32,
        rounded: usize,
    ) {
        let reach = reach.map(|painted| motion.reach(painted));
        match reach.map(|reach| (reach, self.corner(reach, rounded))) {
            Some((reach, None)) => self.closed.push((key, Lifted { opacity, reach })),
            Some((_, Some(rect))) => self.verdicts.push((key, Verdict::Corner(rect))),
            None => self.verdicts.push((key, Verdict::Empty)),
        }
    }

    fn enter_motion(&mut self, motion: Motion) {
        if let Motion::Spin { .. } = motion {
            self.open(Scope::Spin);
        }
    }

    fn leave_motion(&mut self, motion: Motion) {
        if let Motion::Spin { .. } = motion {
            self.close(Scope::Spin.kind());
        }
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
        self.closed.retain(|(key, lifted)| {
            let clear = painted.intersect(lifted.reach).is_empty();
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
        | DisplayItem::PushPathClip { .. }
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
        match (walk.pulse, item, Motion::of_push(item)) {
            (Pulse::Outside, _, Some(motion)) => {
                walk.pulse = walk.start(key, motion);
                walk.enter_motion(motion);
                continue;
            }
            (
                Pulse::Collecting {
                    key,
                    motion,
                    reach,
                    opacity,
                    rounded,
                    inner,
                },
                closing,
                None,
            ) if motion.closed_by(closing) && inner == Inner::default() => {
                walk.pulse = Pulse::Outside;
                walk.leave_motion(motion);
                walk.finish(key, motion, reach, opacity, rounded);
                continue;
            }
            (Pulse::Collecting { .. }, DisplayItem::PushTransform(local), None)
                if is_translation(local) =>
            {
                walk.worlds.push(local.then(walk.world()));
                walk.open(Scope::Transform);
                walk.pulse.nest(|inner| inner.translations += 1);
                continue;
            }
            (Pulse::Collecting { inner, .. }, DisplayItem::PopTransform, None)
                if inner.translations > 0 =>
            {
                walk.close(Scope::Transform.kind());
                walk.pulse.nest(|inner| inner.translations -= 1);
                continue;
            }
            (Pulse::Collecting { .. }, DisplayItem::PushOpacity(value), None)
                if (*value - 1.0).abs() <= f32::EPSILON =>
            {
                walk.open(Scope::Opacity(*value));
                walk.pulse.nest(|inner| inner.opacities += 1);
                continue;
            }
            (Pulse::Collecting { inner, .. }, DisplayItem::PopOpacity, None)
                if inner.opacities > 0 =>
            {
                walk.close(Scope::Opacity(1.0).kind());
                walk.pulse.nest(|inner| inner.opacities -= 1);
                continue;
            }
            (Pulse::Rejected(motion), closing, None) if motion.closed_by(closing) => {
                walk.pulse = Pulse::Outside;
                walk.leave_motion(motion);
                continue;
            }
            (
                Pulse::Collecting {
                    key,
                    motion,
                    reach,
                    opacity,
                    rounded,
                    inner,
                },
                held,
                None,
            ) if motion.holds(held) => {
                let placed = painted_bounds(held, ink, &mut extents)
                    .map(|bounds| walk.place(bounds).inflate(REACH_MARGIN));
                walk.pulse = Pulse::Collecting {
                    key,
                    motion,
                    reach: match (reach, placed) {
                        (Some(reach), Some(placed)) => Some(reach.union(placed)),
                        (reach, placed) => reach.or(placed),
                    },
                    opacity,
                    rounded,
                    inner,
                };
                continue;
            }
            (Pulse::Collecting { key, motion, .. }, _, _) => {
                walk.verdicts.push((key, Verdict::Holds(position)));
                walk.pulse = Pulse::Rejected(motion);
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
            DisplayItem::PushPathClip { .. } => walk.open(Scope::Path),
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
    let lifted = walk.closed.iter().copied().collect();
    walk.verdicts.extend(
        walk.closed
            .into_iter()
            .map(|(key, _)| (key, Verdict::Lifted)),
    );
    Lift {
        lifted,
        verdicts: walk.verdicts,
    }
}
