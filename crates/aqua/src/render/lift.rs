use std::collections::HashMap;

use aqua_core::geometry::{CornerRadii, Point, Transform2D};
use aqua_core::scene::{QuadPulse, Spin};
use aqua_core::{DisplayItem, Rect};
use aqua_motion::Cycle;
use aqua_scene::{Scene, TextExtent};
use aqua_transport::LayerKey;

use super::damage::transformed;

const REACH_MARGIN: f32 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Scope {
    Transform,
    PlainClip,
    Rounded { rect: Rect, corners: CornerRadii },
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

pub(super) fn pulse_cycle(pulse: &QuadPulse) -> Cycle {
    Cycle::Pulse {
        period: f64::from(pulse.period_ms) / 1000.0,
        floor: pulse.min_opacity,
    }
}

pub(super) fn spin_cycle(spin: &Spin) -> Cycle {
    Cycle::Turn {
        period: f64::from(spin.period_ms) / 1000.0,
    }
}

impl Motion {
    fn of_push(item: &DisplayItem) -> Option<Motion> {
        match item {
            DisplayItem::PushQuadPulse(pulse) if pulse_cycle(pulse).moves() => Some(Motion::Pulse),
            DisplayItem::PushSpin(spin) if spin_cycle(spin).moves() => Some(Motion::Spin {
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

    fn holds(item: &DisplayItem, ink: &mut dyn FnMut(u64) -> Option<TextExtent>) -> bool {
        match item {
            DisplayItem::Quad { .. }
            | DisplayItem::BackgroundPaint { .. }
            | DisplayItem::HslaBorder { .. }
            | DisplayItem::SvgMask { .. }
            | DisplayItem::TransformedSvg { .. }
            | DisplayItem::Vector { .. }
            | DisplayItem::VectorPath { .. } => true,
            DisplayItem::Text { run, .. } => ink(run.id).is_some(),
            _ => false,
        }
    }

    fn bakes_corners(self) -> bool {
        matches!(self, Motion::Pulse)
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

fn keeps_shape(local: &Transform2D) -> bool {
    local.a == local.d && local.a > 0.0 && local.b == 0.0 && local.c == 0.0
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Lifted {
    pub opacity: f32,
    pub reach: Rect,
    pub corners: Vec<(Rect, CornerRadii)>,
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
    pub has_motion: bool,
    pub motion_spans: Vec<(usize, usize)>,
    pub closed_reaches: Vec<(usize, Rect)>,
    pub covered_positions: Vec<usize>,
    pub scope_positions: Vec<usize>,
    pub transform_spans: Vec<(usize, Transform2D)>,
}

pub(super) fn is_lift_scope(item: &DisplayItem) -> bool {
    matches!(
        item,
        DisplayItem::PushTransform(_)
            | DisplayItem::PopTransform
            | DisplayItem::PushClip { .. }
            | DisplayItem::PushRoundedClip { .. }
            | DisplayItem::PushPathClip { .. }
            | DisplayItem::PushContentMask { .. }
            | DisplayItem::PopClip
            | DisplayItem::PushOpacity(_)
            | DisplayItem::PopOpacity
            | DisplayItem::PushContentBlur { .. }
            | DisplayItem::PopContentBlur
            | DisplayItem::PushQuadPulse(_)
            | DisplayItem::PopQuadPulse
            | DisplayItem::PushSpin(_)
            | DisplayItem::PopSpin
    )
}

struct Walk {
    worlds: Vec<Transform2D>,
    scopes: Vec<Scope>,
    pulse: Pulse,
    closed: Vec<(LayerKey, Lifted)>,
    closed_reaches: Vec<(usize, Rect)>,
    covered_positions: Vec<usize>,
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
        keeps_shape(&self.world())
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
        match self.eligible() && self.opacity() > 0.0 {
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
        close_pos: usize,
    ) {
        let reach = reach.map(|painted| motion.reach(painted));
        let cut = |walk: &Self, reach: Rect| walk.corners(reach, rounded);
        match reach.map(|reach| (reach, cut(self, reach))) {
            Some((reach, corners)) if corners.is_empty() || motion.bakes_corners() => {
                self.closed.push((
                    key,
                    Lifted {
                        opacity,
                        reach,
                        corners,
                    },
                ));
                self.closed_reaches.push((close_pos, reach));
            }
            Some((_, corners)) => self.verdicts.push((key, Verdict::Corner(corners[0].0))),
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

    fn corners(&self, reach: Rect, rounded: usize) -> Vec<(Rect, CornerRadii)> {
        self.scopes
            .iter()
            .filter_map(|scope| match scope {
                Scope::Rounded { rect, corners } => Some((*rect, *corners)),
                _ => None,
            })
            .take(rounded)
            .filter(|(rect, corners)| !clear_of_corners(reach, *rect, widest(*corners)))
            .collect()
    }

    fn open(&mut self, scope: Scope) {
        self.scopes.push(scope);
    }

    fn close(&mut self, kind: u8) -> bool {
        if self.scopes.last().is_some_and(|scope| scope.kind() == kind) {
            let scope = self.scopes.pop();
            if scope == Some(Scope::Transform) {
                self.worlds.pop();
                return true;
            }
        }
        false
    }

    fn cover(&mut self, painted: Rect, position: usize) {
        let verdicts = &mut self.verdicts;
        let covered_positions = &mut self.covered_positions;
        self.closed.retain(|(key, lifted)| {
            let clear = painted.intersect(lifted.reach).is_empty();
            if !clear {
                verdicts.push((*key, Verdict::Covered(position)));
                if covered_positions.last() != Some(&position) {
                    covered_positions.push(position);
                }
            }
            clear
        });
    }
}

fn scaled(corners: CornerRadii, by: f32) -> CornerRadii {
    CornerRadii {
        top_left: corners.top_left * by,
        top_right: corners.top_right * by,
        bottom_right: corners.bottom_right * by,
        bottom_left: corners.bottom_left * by,
    }
}

fn widest(corners: CornerRadii) -> f32 {
    corners
        .top_left
        .max(corners.top_right)
        .max(corners.bottom_right)
        .max(corners.bottom_left)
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

pub(super) fn painted_bounds_of(
    item: &DisplayItem,
    ink: &mut dyn FnMut(u64) -> Option<TextExtent>,
) -> Option<Rect> {
    match item {
        DisplayItem::Text { at, run, .. } => {
            let origin = Rect::from_origin_size(
                aqua_core::geometry::Point::new(at[0], at[1]),
                aqua_core::geometry::Size::ZERO,
            );
            Some(ink(run.id).map_or(origin, |extent| extent.placed(*at)))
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
    ink: &mut dyn FnMut(u64) -> Option<TextExtent>,
) -> Lift {
    let mut walk = Walk {
        worlds: Vec::new(),
        scopes: Vec::new(),
        pulse: Pulse::Outside,
        closed: Vec::new(),
        closed_reaches: Vec::new(),
        covered_positions: Vec::new(),
        verdicts: Vec::new(),
    };
    let mut has_motion = false;
    let mut motion_spans: Vec<(usize, usize)> = Vec::new();
    let mut scope_positions: Vec<usize> = Vec::new();
    let mut transform_spans: Vec<(usize, Transform2D)> = Vec::new();
    for (position, (id, item)) in scene.ordered().enumerate() {
        if is_lift_scope(item) {
            scope_positions.push(position);
        }
        let key = layer_key(id);
        match (walk.pulse, item, Motion::of_push(item)) {
            (Pulse::Outside, _, Some(motion)) => {
                has_motion = true;
                motion_spans.push((position, usize::MAX));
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
                if let Some(span) = motion_spans.last_mut() {
                    span.1 = position;
                }
                walk.finish(key, motion, reach, opacity, rounded, position);
                continue;
            }
            (Pulse::Collecting { .. }, DisplayItem::PushTransform(local), None)
                if keeps_shape(local) =>
            {
                walk.worlds.push(local.then(walk.world()));
                transform_spans.push((position, walk.world()));
                walk.open(Scope::Transform);
                walk.pulse.nest(|inner| inner.translations += 1);
                continue;
            }
            (Pulse::Collecting { inner, .. }, DisplayItem::PopTransform, None)
                if inner.translations > 0 =>
            {
                if walk.close(Scope::Transform.kind()) {
                    transform_spans.push((position, walk.world()));
                }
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
                if let Some(span) = motion_spans.last_mut() {
                    span.1 = position;
                }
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
            ) if Motion::holds(held, ink) => {
                let placed = painted_bounds_of(held, ink)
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
                transform_spans.push((position, walk.world()));
                walk.open(Scope::Transform);
            }
            DisplayItem::PopTransform => {
                if walk.close(Scope::Transform.kind()) {
                    transform_spans.push((position, walk.world()));
                }
            }
            DisplayItem::PushClip { bounds, radius } => walk.open(match *radius > 0.0 {
                true => Scope::Rounded {
                    rect: walk.place(*bounds),
                    corners: CornerRadii::uniform(*radius * walk.world().a),
                },
                false => Scope::PlainClip,
            }),
            DisplayItem::PushRoundedClip { bounds, corners } => walk.open(Scope::Rounded {
                rect: walk.place(*bounds),
                corners: scaled(*corners, walk.world().a),
            }),
            DisplayItem::PushPathClip { .. } => walk.open(Scope::Path),
            DisplayItem::PushContentMask { .. } => walk.open(Scope::PlainClip),
            DisplayItem::PopClip => {
                walk.close(Scope::PlainClip.kind());
            }
            DisplayItem::PushOpacity(opacity) => walk.open(Scope::Opacity(*opacity)),
            DisplayItem::PopOpacity => {
                walk.close(Scope::Opacity(1.0).kind());
            }
            DisplayItem::PushContentBlur { .. } => walk.open(Scope::Blur),
            DisplayItem::PopContentBlur => {
                walk.close(Scope::Blur.kind());
            }
            _ => {}
        }
        if walk.closed.is_empty() {
            continue;
        }
        if let Some(bounds) = painted_bounds_of(item, ink) {
            let painted = walk.place(bounds);
            walk.cover(painted, position);
        }
    }
    if !has_motion {
        scope_positions.clear();
        transform_spans.clear();
    }
    let lifted = walk.closed.iter().cloned().collect();
    walk.verdicts.extend(
        walk.closed
            .into_iter()
            .map(|(key, _)| (key, Verdict::Lifted)),
    );
    Lift {
        lifted,
        verdicts: walk.verdicts,
        has_motion,
        motion_spans,
        closed_reaches: walk.closed_reaches,
        covered_positions: walk.covered_positions,
        scope_positions,
        transform_spans,
    }
}
