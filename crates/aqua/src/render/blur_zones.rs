use aqua_core::Rect;
use aqua_graph::blur::reach;
use aqua_graph::Repaint;

const MAX_LOCAL_ZONES: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum BlurZone {
    Whole(Rect),
    Local {
        bounds: Rect,
        radius: f32,
    },
    Sampled {
        bounds: Rect,
        radius: f32,
        within: Rect,
    },
}

#[derive(Clone, Copy, Debug)]
struct LocalZone {
    bounds: Rect,
    reach: f32,
}

#[derive(Clone, Copy, Debug)]
struct Spread {
    rect: Rect,
    passed: u32,
}

#[derive(Debug)]
pub(super) struct DeviceZones {
    frame: Rect,
    whole: Vec<Rect>,
    local: Vec<LocalZone>,
}

impl DeviceZones {
    pub(super) fn of(zones: &[BlurZone], scale: f32, frame: Rect) -> Self {
        let placed = |rect: Rect| {
            Rect::from_edges(
                (rect.x * scale).floor(),
                (rect.y * scale).floor(),
                (rect.right() * scale).ceil(),
                (rect.bottom() * scale).ceil(),
            )
            .intersect(frame)
        };
        let locals = zones
            .iter()
            .filter(|zone| matches!(zone, BlurZone::Local { .. }))
            .count();
        let mut whole = Vec::new();
        let mut local = Vec::new();
        for zone in zones {
            let (bounds, reach_of) = match *zone {
                BlurZone::Whole(bounds) => (placed(bounds), None),
                BlurZone::Local { bounds, radius } => (placed(bounds), Some(radius)),
                BlurZone::Sampled {
                    bounds,
                    radius,
                    within,
                } => (
                    placed(bounds)
                        .inflate(reach(radius * scale))
                        .intersect(placed(within)),
                    None,
                ),
            };
            match reach_of {
                _ if bounds.is_empty() => {}
                Some(radius) if locals <= MAX_LOCAL_ZONES => local.push(LocalZone {
                    bounds,
                    reach: reach(radius * scale),
                }),
                _ => whole.push(bounds),
            }
        }
        Self {
            frame,
            whole,
            local,
        }
    }

    pub(super) fn spread(&self, damage: &mut Vec<Rect>) -> bool {
        let changed = damage.len();
        let mut spreading: Vec<Spread> = damage
            .iter()
            .map(|rect| Spread {
                rect: *rect,
                passed: 0,
            })
            .collect();
        let mut waiting = self.whole.clone();
        let mut next = 0;
        loop {
            while let Some(from) = spreading.get(next).copied() {
                next += 1;
                for (index, zone) in self.local.iter().enumerate() {
                    let passed = from.passed | 1 << index;
                    if passed == from.passed || !from.rect.overlaps(zone.bounds) {
                        continue;
                    }
                    let rect = from.rect.inflate(zone.reach).intersect(zone.bounds);
                    let known = spreading
                        .iter()
                        .any(|seen| seen.passed & !passed == 0 && contains(seen.rect, rect));
                    if !known {
                        spreading.push(Spread { rect, passed });
                    }
                }
            }
            let Some(index) = waiting
                .iter()
                .position(|zone| spreading.iter().any(|seen| seen.rect.overlaps(*zone)))
            else {
                break;
            };
            spreading.push(Spread {
                rect: waiting.swap_remove(index),
                passed: 0,
            });
        }
        damage.extend(spreading.drain(changed..).map(|seen| seen.rect));
        damage.len() > changed
    }

    pub(super) fn repaint_bounds(&self, region: Rect) -> Rect {
        self.cover_whole(region, |covered| covered)
            .intersect(self.frame)
    }

    pub(super) fn repaint(&self, shown: Rect) -> Repaint {
        let margin: f32 = self.local.iter().map(|zone| zone.reach).sum();
        let sampled =
            |covered: Rect| match self.local.iter().any(|zone| zone.bounds.overlaps(covered)) {
                true => covered.inflate(margin),
                false => covered,
            };
        let drawn = sampled(self.cover_whole(shown, sampled)).intersect(self.frame);
        Repaint { shown, drawn }
    }

    fn cover_whole(&self, region: Rect, sampled: impl Fn(Rect) -> Rect) -> Rect {
        let mut covered = region;
        while let Some(zone) = self
            .whole
            .iter()
            .find(|zone| sampled(covered).overlaps(**zone) && !contains(covered, **zone))
        {
            covered = covered.union(*zone);
        }
        covered
    }
}

fn contains(outer: Rect, inner: Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom()
}
