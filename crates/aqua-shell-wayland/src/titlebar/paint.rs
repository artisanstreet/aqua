use super::layout::{self, Controls, BUTTON, HEIGHT, RADIUS};
use crate::TitleMask;
use aqua_protocol::CaptionControl;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Rgba([f32; 4]);

impl Rgba {
    const fn grey(value: f32, alpha: f32) -> Self {
        Rgba([value, value, value, alpha])
    }

    fn with_alpha(self, alpha: f32) -> Self {
        let [r, g, b, a] = self.0;
        Rgba([r, g, b, a * alpha])
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Palette {
    background: Rgba,
    foreground: Rgba,
    shade: Rgba,
}

fn palette(dark: bool, active: bool) -> Palette {
    match (dark, active) {
        (false, true) => Palette {
            background: Rgba::grey(0.922, 1.0),
            foreground: Rgba::grey(0.18, 1.0),
            shade: Rgba::grey(0.0, 0.12),
        },
        (false, false) => Palette {
            background: Rgba::grey(0.98, 1.0),
            foreground: Rgba::grey(0.18, 0.5),
            shade: Rgba::grey(0.0, 0.08),
        },
        (true, true) => Palette {
            background: Rgba::grey(0.188, 1.0),
            foreground: Rgba::grey(1.0, 1.0),
            shade: Rgba::grey(0.0, 0.36),
        },
        (true, false) => Palette {
            background: Rgba::grey(0.141, 1.0),
            foreground: Rgba::grey(1.0, 0.5),
            shade: Rgba::grey(0.0, 0.3),
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Emphasis {
    Idle,
    Hovered,
    Pressed,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Look {
    pub width: f64,
    pub scale: f64,
    pub dark: bool,
    pub active: bool,
    pub maximized: bool,
    pub rounded: bool,
    pub controls: Controls,
    pub hover: Option<CaptionControl>,
    pub pressed: Option<CaptionControl>,
}

impl Look {
    pub(crate) fn physical(&self) -> (u32, u32) {
        (
            (self.width * self.scale).round().max(1.0) as u32,
            (HEIGHT * self.scale).round().max(1.0) as u32,
        )
    }

    fn emphasis(&self, control: CaptionControl) -> Emphasis {
        match (self.pressed == Some(control), self.hover == Some(control)) {
            (true, true) => Emphasis::Pressed,
            (_, true) | (true, false) => Emphasis::Hovered,
            (false, false) => Emphasis::Idle,
        }
    }
}

pub(crate) struct Canvas {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl Canvas {
    fn new(width: u32, height: u32) -> Self {
        Canvas {
            width,
            height,
            bgra: vec![0; width as usize * height as usize * 4],
        }
    }

    fn blend(&mut self, x: u32, y: u32, color: Rgba, coverage: f32) {
        let alpha = color.0[3] * coverage.clamp(0.0, 1.0);
        if alpha <= 0.0 || x >= self.width || y >= self.height {
            return;
        }
        let at = (y as usize * self.width as usize + x as usize) * 4;
        let pixel = &mut self.bgra[at..at + 4];
        let [r, g, b, _] = color.0;
        let keep = 1.0 - alpha;
        let mix = |source: f32, destination: u8| {
            (source * alpha * 255.0 + f32::from(destination) * keep).round() as u8
        };
        pixel[0] = mix(b, pixel[0]);
        pixel[1] = mix(g, pixel[1]);
        pixel[2] = mix(r, pixel[2]);
        pixel[3] = mix(1.0, pixel[3]);
    }
}

fn corner_coverage(x: f32, y: f32, width: f32, radius: f32) -> f32 {
    let distance = |cx: f32| ((x - cx).powi(2) + (y - radius).powi(2)).sqrt() - radius;
    match (y < radius, x < radius, x > width - radius) {
        (true, true, _) => 0.5 - distance(radius),
        (true, _, true) => 0.5 - distance(width - radius),
        _ => 1.0,
    }
}

fn segment_distance(point: (f32, f32), from: (f32, f32), to: (f32, f32)) -> f32 {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length = dx * dx + dy * dy;
    let t = match length > 0.0 {
        true => (((point.0 - from.0) * dx + (point.1 - from.1) * dy) / length).clamp(0.0, 1.0),
        false => 0.0,
    };
    let (nx, ny) = (from.0 + t * dx, from.1 + t * dy);
    ((point.0 - nx).powi(2) + (point.1 - ny).powi(2)).sqrt()
}

type Stroke = ((f32, f32), (f32, f32));

fn glyph(control: CaptionControl, maximized: bool) -> &'static [Stroke] {
    match (control, maximized) {
        (CaptionControl::Minimize, _) => &[((-4.0, 3.5), (4.0, 3.5))],
        (CaptionControl::Maximize, false) => &[
            ((-4.0, -4.0), (4.0, -4.0)),
            ((4.0, -4.0), (4.0, 4.0)),
            ((4.0, 4.0), (-4.0, 4.0)),
            ((-4.0, 4.0), (-4.0, -4.0)),
        ],
        (CaptionControl::Maximize, true) => &[
            ((-4.0, -1.5), (1.5, -1.5)),
            ((1.5, -1.5), (1.5, 4.0)),
            ((1.5, 4.0), (-4.0, 4.0)),
            ((-4.0, 4.0), (-4.0, -1.5)),
            ((-1.5, -4.0), (4.0, -4.0)),
            ((4.0, -4.0), (4.0, 1.5)),
        ],
        (CaptionControl::Close, _) => &[((-4.0, -4.0), (4.0, 4.0)), ((-4.0, 4.0), (4.0, -4.0))],
    }
}

fn paint_button(canvas: &mut Canvas, look: &Look, palette: Palette, button: layout::Button) {
    let scale = look.scale as f32;
    let radius = BUTTON as f32 / 2.0 * scale;
    let center = (
        button.center.0 as f32 * scale,
        button.center.1 as f32 * scale,
    );
    let fill = palette
        .foreground
        .with_alpha(match look.emphasis(button.control) {
            Emphasis::Idle => 0.08,
            Emphasis::Hovered => 0.15,
            Emphasis::Pressed => 0.28,
        });
    let strokes = glyph(button.control, look.maximized);
    let half = 0.6 * scale;
    let left = (center.0 - radius - 1.0).floor().max(0.0) as u32;
    let top = (center.1 - radius - 1.0).floor().max(0.0) as u32;
    let right = ((center.0 + radius + 1.0).ceil() as u32).min(canvas.width);
    let bottom = ((center.1 + radius + 1.0).ceil() as u32).min(canvas.height);
    for y in top..bottom {
        for x in left..right {
            let point = (x as f32 + 0.5, y as f32 + 0.5);
            let from_center = ((point.0 - center.0).powi(2) + (point.1 - center.1).powi(2)).sqrt();
            canvas.blend(x, y, fill, radius + 0.5 - from_center);
            let local = ((point.0 - center.0) / scale, (point.1 - center.1) / scale);
            let nearest = strokes
                .iter()
                .map(|(from, to)| segment_distance(local, *from, *to) * scale)
                .fold(f32::MAX, f32::min);
            canvas.blend(x, y, palette.foreground, half + 0.5 - nearest);
        }
    }
}

fn paint_title(canvas: &mut Canvas, look: &Look, palette: Palette, title: &TitleMask) {
    let scale = look.scale;
    let (span_left, span_right) = layout::title_span(look.width, look.controls);
    let (span_left, span_right) = (
        (span_left * scale).round() as i64,
        (span_right * scale).round() as i64,
    );
    let centered = (i64::from(canvas.width) - i64::from(title.width)) / 2;
    let x0 = centered.clamp(
        span_left,
        (span_right - i64::from(title.width)).max(span_left),
    );
    let y0 = (i64::from(canvas.height) - i64::from(title.height)) / 2;
    for row in 0..title.height {
        for column in 0..title.width {
            let (x, y) = (x0 + i64::from(column), y0 + i64::from(row));
            if x < span_left || x >= span_right || y < 0 {
                continue;
            }
            let coverage = title.alpha[(row * title.width + column) as usize];
            canvas.blend(
                x as u32,
                y as u32,
                palette.foreground,
                f32::from(coverage) / 255.0,
            );
        }
    }
}

pub(crate) fn paint(look: &Look, title: Option<&TitleMask>) -> Canvas {
    let (width, height) = look.physical();
    let mut canvas = Canvas::new(width, height);
    let palette = palette(look.dark, look.active);
    let radius = match look.rounded {
        true => RADIUS as f32 * look.scale as f32,
        false => 0.0,
    };
    let shade = (look.scale.round().max(1.0)) as u32;
    for y in 0..height {
        for x in 0..width {
            let coverage = corner_coverage(x as f32 + 0.5, y as f32 + 0.5, width as f32, radius);
            canvas.blend(x, y, palette.background, coverage);
            if y >= height.saturating_sub(shade) {
                canvas.blend(x, y, palette.shade, coverage);
            }
        }
    }
    if let Some(title) = title {
        paint_title(&mut canvas, look, palette, title);
    }
    for button in layout::buttons(look.width, look.controls) {
        paint_button(&mut canvas, look, palette, button);
    }
    canvas
}

pub(crate) fn title_size(scale: f64) -> f32 {
    (14.0 * scale) as f32
}

pub(crate) fn title_width(look: &Look) -> u32 {
    let (left, right) = layout::title_span(look.width, look.controls);
    ((right - left) * look.scale).max(0.0) as u32
}
