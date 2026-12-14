use aqua_core::{CornerRadii, Rect};

use super::PaintCommand;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Radii {
    pub top_left: f32,
    pub top_right: f32,
    pub bottom_right: f32,
    pub bottom_left: f32,
}

impl Radii {
    #[must_use]
    pub fn uniform(radius: f32) -> Self {
        Self {
            top_left: radius,
            top_right: radius,
            bottom_right: radius,
            bottom_left: radius,
        }
    }

    #[must_use]
    pub fn scaled(corners: CornerRadii, scale: f32) -> Self {
        Self {
            top_left: corners.top_left.max(0.0) * scale,
            top_right: corners.top_right.max(0.0) * scale,
            bottom_right: corners.bottom_right.max(0.0) * scale,
            bottom_left: corners.bottom_left.max(0.0) * scale,
        }
    }

    #[must_use]
    pub fn is_uniform(self) -> bool {
        self.top_left == self.top_right
            && self.top_left == self.bottom_right
            && self.top_left == self.bottom_left
    }

    #[must_use]
    pub fn max(self) -> f32 {
        self.top_left
            .max(self.top_right)
            .max(self.bottom_right)
            .max(self.bottom_left)
    }

    #[must_use]
    pub fn fitted(self, bounds: Rect) -> Self {
        let ratio = |room: f32, sum: f32| match sum > room && sum > 0.0 {
            true => room / sum,
            false => 1.0,
        };
        let factor = ratio(bounds.w, self.top_left + self.top_right)
            .min(ratio(bounds.w, self.bottom_left + self.bottom_right))
            .min(ratio(bounds.h, self.top_left + self.bottom_left))
            .min(ratio(bounds.h, self.top_right + self.bottom_right))
            .max(0.0);
        self.scale(factor)
    }

    #[must_use]
    pub fn clip(self, rect: Rect) -> PaintCommand {
        let radii = self.fitted(rect);
        if radii.max() == 0.0 {
            PaintCommand::PushClip(rect)
        } else if radii.is_uniform() {
            PaintCommand::PushRoundedClip {
                rect,
                radius: radii.top_left,
            }
        } else {
            PaintCommand::PushCornerClip { rect, radii }
        }
    }

    #[must_use]
    pub fn scale(self, scale: f32) -> Self {
        Self {
            top_left: self.top_left * scale,
            top_right: self.top_right * scale,
            bottom_right: self.bottom_right * scale,
            bottom_left: self.bottom_left * scale,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    pub clip: Option<Rect>,
    pub radius: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Pieces {
    items: [Piece; 4],
    len: usize,
}

impl Pieces {
    fn of<const N: usize>(items: [Piece; N]) -> Self {
        let blank = Piece {
            clip: None,
            radius: 0.0,
        };
        let mut all = [blank; 4];
        all[..N].copy_from_slice(&items);
        Self { items: all, len: N }
    }
}

impl std::ops::Deref for Pieces {
    type Target = [Piece];

    fn deref(&self) -> &[Piece] {
        &self.items[..self.len]
    }
}

impl IntoIterator for Pieces {
    type Item = Piece;
    type IntoIter = std::iter::Take<std::array::IntoIter<Piece, 4>>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter().take(self.len)
    }
}

#[must_use]
pub fn pieces(bounds: Rect, radii: Radii, reach: f32) -> Pieces {
    let radii = radii.fitted(bounds);
    let left = bounds.x - reach;
    let top = bounds.y - reach;
    let right = bounds.right() + reach;
    let bottom = bounds.bottom() + reach;
    let mid_x = (bounds.x + bounds.w * 0.5).round();
    let mid_y = (bounds.y + bounds.h * 0.5).round();
    let area = |l: f32, t: f32, r: f32, b: f32| Some(Rect::from_edges(l, t, r, b));
    match (
        radii.is_uniform(),
        radii.top_left == radii.top_right && radii.bottom_left == radii.bottom_right,
        radii.top_left == radii.bottom_left && radii.top_right == radii.bottom_right,
    ) {
        (true, _, _) => Pieces::of([Piece {
            clip: None,
            radius: radii.top_left,
        }]),
        (false, true, _) => Pieces::of([
            Piece {
                clip: area(left, top, right, mid_y),
                radius: radii.top_left,
            },
            Piece {
                clip: area(left, mid_y, right, bottom),
                radius: radii.bottom_left,
            },
        ]),
        (false, false, true) => Pieces::of([
            Piece {
                clip: area(left, top, mid_x, bottom),
                radius: radii.top_left,
            },
            Piece {
                clip: area(mid_x, top, right, bottom),
                radius: radii.top_right,
            },
        ]),
        (false, false, false) => Pieces::of([
            Piece {
                clip: area(left, top, mid_x, mid_y),
                radius: radii.top_left,
            },
            Piece {
                clip: area(mid_x, top, right, mid_y),
                radius: radii.top_right,
            },
            Piece {
                clip: area(mid_x, mid_y, right, bottom),
                radius: radii.bottom_right,
            },
            Piece {
                clip: area(left, mid_y, mid_x, bottom),
                radius: radii.bottom_left,
            },
        ]),
    }
}
