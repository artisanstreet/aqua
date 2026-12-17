#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarEdge {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlBar {
    pub edge: BarEdge,
    pub width: f64,
    pub clear_from: f64,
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
    pub fn middle(self) -> f64 {
        f64::midpoint(self.start, self.end)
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
                clear_from: bar.clear_from * factor,
                ..bar
            }),
            fold: self.fold.map(|fold| match fold {
                Fold::Upright(band, bend) => Fold::Upright(band.scaled(factor), bend),
                Fold::Level(band, bend) => Fold::Level(band.scaled(factor), bend),
            }),
        }
    }
}
