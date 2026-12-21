use aqua_core::{Oklch, Rect};
use aqua_graph::{
    Extent, GlyphInstance, ImageInstance, QuadInstance, ShadowCast, ShadowInstance, SlugInstance,
    SolidColor, SolidInstance,
};

pub fn rect(rect: Rect) -> [f32; 4] {
    [rect.x, rect.y, rect.w, rect.h]
}

fn clip(clip: Option<Rect>) -> [f32; 4] {
    clip.map(rect).unwrap_or([-1.0e5, -1.0e5, 2.0e5, 2.0e5])
}

fn oklab(color: Oklch) -> [f32; 4] {
    let hue = color.h.to_radians();
    [
        color.l,
        color.c * hue.cos(),
        color.c * hue.sin(),
        color.alpha.clamp(0.0, 1.0),
    ]
}

pub fn solid(instance: &SolidInstance) -> [u32; 9] {
    let (fill, srgba) = match instance.fill {
        SolidColor::Oklch(color) => ([color.l, color.c, color.h, color.alpha], 0),
        SolidColor::Srgba(color) => (color.to_srgba(), 1),
    };
    let [x, y, w, h] = rect(instance.bounds).map(f32::to_bits);
    let [a, b, c, d] = fill.map(f32::to_bits);
    [x, y, w, h, a, b, c, d, srgba]
}

pub fn quad(instance: &QuadInstance) -> [[f32; 4]; 10] {
    let (line, first, second, offsets, gradient) = match instance.gradient {
        Some(gradient) => (
            [
                gradient.start[0],
                gradient.start[1],
                gradient.end[0],
                gradient.end[1],
            ],
            oklab(gradient.stops[0].color),
            oklab(gradient.stops[1].color),
            [gradient.stops[0].offset, gradient.stops[1].offset, 0.0, 0.0],
            1.0,
        ),
        None => ([0.0; 4], [0.0; 4], [0.0; 4], [0.0; 4], 0.0),
    };
    [
        rect(instance.bounds),
        clip(instance.clip),
        [
            instance.radius,
            instance.border_width,
            instance.opacity,
            gradient,
        ],
        instance.fill.to_gpu(),
        instance.border_color.to_srgba(),
        line,
        first,
        second,
        offsets,
        instance.linear.pack(),
    ]
}

pub fn shadow(instance: &ShadowInstance) -> [[f32; 4]; 5] {
    let cast = match instance.cast {
        ShadowCast::Whole => 0.0,
        ShadowCast::Outside => 1.0,
        ShadowCast::Inset => 2.0,
    };
    [
        rect(instance.bounds),
        clip(instance.clip),
        [
            instance.radius,
            instance.sigma,
            instance.spread,
            instance.opacity,
        ],
        [instance.offset[0], instance.offset[1], cast, 0.0],
        instance.color.to_gpu(),
    ]
}

pub fn glyph(instance: &GlyphInstance) -> [[f32; 4]; 4] {
    [
        rect(instance.bounds),
        rect(instance.texels),
        clip(instance.clip),
        instance
            .color
            .to_gpu()
            .map(|value| value * instance.opacity),
    ]
}

pub fn slug(instance: &SlugInstance) -> [[f32; 4]; 5] {
    let [a, b, c, d] = instance.linear.pack();
    [
        [instance.origin[0], instance.origin[1], a, b],
        [c, d, instance.glyph as f32, 0.0],
        instance.em_bounds,
        clip(instance.clip),
        instance
            .color
            .to_gpu()
            .map(|value| value * instance.opacity),
    ]
}

pub fn image(instance: &ImageInstance) -> [[f32; 4]; 5] {
    let (transform, masked) = match instance.mask {
        Some(mask) => (
            [mask.offset[0], mask.offset[1], mask.scale[0], mask.scale[1]],
            1.0,
        ),
        None => (instance.linear.pack(), 0.0),
    };
    [
        rect(instance.bounds),
        rect(instance.texels),
        clip(instance.clip),
        [
            instance.radius,
            instance.opacity,
            instance.clip.map_or(0.0, |_| instance.clip_radius),
            masked,
        ],
        transform,
    ]
}

pub fn uniform(
    extent: Extent,
    source: Extent,
    opacity: f32,
    region: [f32; 4],
    values: [f32; 4],
    matrix: Option<&[f32; 20]>,
) -> [f32; 36] {
    let mut uniform = [0.0; 36];
    uniform[..4].copy_from_slice(&[extent.width as f32, extent.height as f32, opacity, 0.0]);
    uniform[4..8].copy_from_slice(&region);
    uniform[8..12].copy_from_slice(&values);
    uniform[12..14].copy_from_slice(&[source.width as f32, source.height as f32]);
    if let Some(matrix) = matrix {
        uniform[16..].copy_from_slice(matrix);
    }
    uniform
}
