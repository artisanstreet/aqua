struct Frame {
    viewport: vec2<f32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(16) var source: texture_2d<f32>;
@group(0) @binding(17) var mask: texture_2d<f32>;

struct Picture {
    @location(0) bounds: vec4<f32>,
    @location(1) texels: vec4<f32>,
    @location(2) clip: vec4<f32>,
    @location(3) linear: vec4<f32>,
    @location(4) mask_place: vec4<f32>,
    @location(5) radius: f32,
    @location(6) clip_radius: f32,
    @location(7) opacity: f32,
    @location(8) masked: u32,
    @builtin(vertex_index) vertex: u32,
}

struct Shaded {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) bounds: vec4<f32>,
    @location(1) @interpolate(flat) texels: vec4<f32>,
    @location(2) @interpolate(flat) clip: vec4<f32>,
    @location(3) @interpolate(flat) linear: vec4<f32>,
    @location(4) @interpolate(flat) mask_place: vec4<f32>,
    @location(5) @interpolate(flat) radius: f32,
    @location(6) @interpolate(flat) clip_radius: f32,
    @location(7) @interpolate(flat) opacity: f32,
    @location(8) @interpolate(flat) masked: u32,
}

@vertex
fn vs(i: Picture) -> Shaded {
    let half_size = i.bounds.zw * 0.5;
    let center = i.bounds.xy + half_size;
    let reach = reach_of(i.linear, half_size) + 1.0;
    let place = covering(i.vertex, center - reach, center + reach, i.clip);
    return Shaded(
        to_clip(place, frame.viewport), i.bounds, i.texels, i.clip, i.linear, i.mask_place, i.radius,
        i.clip_radius, i.opacity, i.masked,
    );
}

fn mask_at(texel: vec2<f32>) -> f32 {
    return textureLoad(mask, vec2<i32>(texel), 0).r;
}

fn mask_cover(p: vec2<f32>, place: vec4<f32>) -> f32 {
    let at = p * place.zw + place.xy - 0.5;
    let base = floor(at);
    let part = at - base;
    let upper = mix(mask_at(base), mask_at(base + vec2<f32>(1.0, 0.0)), part.x);
    let lower = mix(mask_at(base + vec2<f32>(0.0, 1.0)), mask_at(base + 1.0), part.x);
    return mix(upper, lower, part.y);
}

fn texel_at(texel: vec2<f32>, region: vec4<f32>) -> vec4<f32> {
    return textureLoad(source, vec2<i32>(clamp(texel, region.xy, region.xy + region.zw - 1.0)), 0);
}

fn color_at(at: vec2<f32>, region: vec4<f32>) -> vec4<f32> {
    let base = floor(at);
    let part = at - base;
    let upper = mix(texel_at(base, region), texel_at(base + vec2<f32>(1.0, 0.0), region), part.x);
    let lower = mix(texel_at(base + vec2<f32>(0.0, 1.0), region), texel_at(base + 1.0, region), part.x);
    return mix(upper, lower, part.y);
}

fn cover_of(i: Shaded, q: vec2<f32>) -> f32 {
    let p = i.position.xy;
    let scale = select(scale_of(i.linear), 1.0, is_identity(i.linear));
    let inside = clamp(0.5 - box_distance(q, i.bounds, i.radius) * scale, 0.0, 1.0);
    let cover = inside * box_cover(p, i.clip, i.clip_radius) * i.opacity;
    if i.masked == 1u {
        return cover * mask_cover(p, i.mask_place);
    }
    return cover;
}

@fragment
fn fs(i: Shaded) -> @location(0) vec4<f32> {
    let q = to_local(i.linear, i.bounds.xy + i.bounds.zw * 0.5, i.position.xy);
    let uv = (q - i.bounds.xy) / max(i.bounds.zw, vec2<f32>(1.0e-4));
    return color_at(i.texels.xy + uv * i.texels.zw - 0.5, i.texels) * cover_of(i, q);
}
