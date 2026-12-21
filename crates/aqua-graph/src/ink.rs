use crate::Linear2;
use aqua_core::{scene::TextGradient, Rect, Transform2D};

#[cfg_attr(target_arch = "wasm32", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextInk {
    origin: [f32; 2],
    axes: Linear2,
    colors: [[f32; 4]; 2],
    radial: bool,
}

impl TextInk {
    pub fn new(gradient: TextGradient, bounds: Rect, transform: Transform2D) -> Option<Self> {
        let inverse = Linear2::of(transform).inverse()?;
        let (center, axes, colors, radial) = match gradient {
            TextGradient::Linear { start, end, colors } => {
                let x = (end[0] - start[0]) * bounds.w;
                let y = (end[1] - start[1]) * bounds.h;
                let length_squared = x * x + y * y;
                if length_squared <= 0.0 {
                    return None;
                }
                (
                    start,
                    Linear2 {
                        a: x / length_squared,
                        b: 0.0,
                        c: y / length_squared,
                        d: 0.0,
                    },
                    colors,
                    false,
                )
            }
            TextGradient::Radial {
                center,
                radii,
                colors,
            } => {
                let x = radii[0] * bounds.w;
                let y = radii[1] * bounds.h;
                if x <= 0.0 || y <= 0.0 {
                    return None;
                }
                (
                    center,
                    Linear2 {
                        a: x.recip(),
                        b: 0.0,
                        c: 0.0,
                        d: y.recip(),
                    },
                    colors,
                    true,
                )
            }
        };
        let point = transform.apply(aqua_core::Point::new(
            bounds.x + center[0] * bounds.w,
            bounds.y + center[1] * bounds.h,
        ));
        let ink = Self {
            origin: [point.x, point.y],
            axes: inverse.then(axes),
            colors: colors.map(|color| color.to_gpu()),
            radial,
        };
        ink.matrix_rows()
            .iter()
            .all(|v| v.is_finite())
            .then_some(ink)
    }

    pub fn transformed(self, transform: Transform2D) -> Option<Self> {
        let origin = transform.apply(aqua_core::Point::new(self.origin[0], self.origin[1]));
        Some(Self {
            origin: [origin.x, origin.y],
            axes: Linear2::of(transform).inverse()?.then(self.axes),
            ..self
        })
    }

    pub fn translated(self, dx: f32, dy: f32) -> Self {
        Self {
            origin: [self.origin[0] + dx, self.origin[1] + dy],
            ..self
        }
    }

    pub fn sample(&self, x: f32, y: f32, opacity: f32) -> [f32; 4] {
        let [u, v] = self.axes.apply([x - self.origin[0], y - self.origin[1]]);
        let t = if self.radial { u.hypot(v) } else { u }.clamp(0.0, 1.0);
        std::array::from_fn(|channel| {
            (self.colors[0][channel] * (1.0 - t) + self.colors[1][channel] * t) * opacity
        })
    }

    pub fn matrix_rows(&self) -> [f32; 20] {
        let mut rows = [0.0; 20];
        rows[..4].copy_from_slice(&self.colors[0]);
        rows[4..8].copy_from_slice(&self.colors[1]);
        rows[8..12].copy_from_slice(&[self.axes.a, self.axes.c, self.axes.b, self.axes.d]);
        rows[12..14].copy_from_slice(&self.origin);
        rows[14] = if self.radial { 2.0 } else { 1.0 };
        rows
    }
}

impl crate::PassKind {
    pub fn text_uniforms(&self) -> Option<[f32; 20]> {
        match self {
            Self::Glyphs { ink: Some(ink), .. } | Self::Slug { ink: Some(ink), .. } => {
                Some(ink.matrix_rows())
            }
            Self::Slug {
                shimmer: Some(shimmer),
                ..
            } => Some(shimmer.matrix_rows()),
            _ => None,
        }
    }
}
