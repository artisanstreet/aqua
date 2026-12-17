#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarEdge {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlBar {
    pub edge: BarEdge,
    pub width: f64,
    pub clear: Band,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bend {
    Flat,
    Bent,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub start: f64,
    pub end: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fold {
    Upright(Band, Bend),
    Level(Band, Bend),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Posture {
    pub bar: Option<ControlBar>,
    pub fold: Option<Fold>,
}

impl Band {
    #[must_use]
    pub fn longest_clear_of(self, covered: &[Self]) -> Self {
        let mut covered = covered.to_vec();
        covered.sort_by(|a, b| a.start.total_cmp(&b.start));
        let mut cursor = self.start;
        let mut longest = Self {
            start: self.start,
            end: self.start,
        };
        let end = Self {
            start: self.end,
            end: self.end,
        };
        for cover in covered.into_iter().chain([end]) {
            let gap = Self {
                start: cursor,
                end: cover.start.min(self.end),
            };
            if gap.length() > longest.length() {
                longest = gap;
            }
            cursor = cursor.max(cover.end);
        }
        longest
    }

    fn length(self) -> f64 {
        self.end - self.start
    }

    fn scaled(self, factor: f64) -> Self {
        Self {
            start: self.start * factor,
            end: self.end * factor,
        }
    }
}

impl Posture {
    pub const PLAIN: Self = Self {
        bar: None,
        fold: None,
    };

    #[must_use]
    pub fn scaled(self, factor: f64) -> Self {
        Self {
            bar: self.bar.map(|bar| ControlBar {
                width: bar.width * factor,
                clear: bar.clear.scaled(factor),
                ..bar
            }),
            fold: self.fold.map(|fold| match fold {
                Fold::Upright(band, bend) => Fold::Upright(band.scaled(factor), bend),
                Fold::Level(band, bend) => Fold::Level(band.scaled(factor), bend),
            }),
        }
    }
}
