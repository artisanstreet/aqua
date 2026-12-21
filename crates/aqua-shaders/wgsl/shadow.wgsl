struct Frame {
    viewport: vec2<f32>,
    opacity: f32,
    frame_pad: f32,
    region: vec4<f32>,
    values: vec4<f32>,
    source_size: vec2<f32>,
    texture_index: u32,
    frame_pad2: u32,
    matrix_rows: array<vec4<f32>, 5>,
}

@group(0) @binding(0) var<uniform> frame: Frame;

const HARD_EDGE_SIGMA: f32 = 0.05;

fn to_clip(pixel: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(
        pixel.x / frame.viewport.x * 2.0 - 1.0,
        1.0 - pixel.y / frame.viewport.y * 2.0,
        0.0,
        1.0,
    );
}

fn box_distance(p: vec2<f32>, bounds: vec4<f32>, radius: f32) -> f32 {
    let half_size = bounds.zw * 0.5;
    let relative = p - bounds.xy - half_size;
    let q = abs(relative) - half_size + radius;
    if radius == 0.0 {
        return max(q.x, q.y);
    }
    return length(max(q, vec2<f32>(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

struct ShadowIn {
    @location(0) bounds: vec4<f32>,
    @location(1) clip: vec4<f32>,
    @location(2) shape: vec4<f32>,
    @location(3) offset: vec4<f32>,
    @location(4) color: vec4<f32>,
    @builtin(vertex_index) vertex: u32,
}

struct ShadowOut {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) bounds: vec4<f32>,
    @location(1) @interpolate(flat) clip: vec4<f32>,
    @location(2) @interpolate(flat) shape: vec4<f32>,
    @location(3) @interpolate(flat) offset: vec4<f32>,
    @location(4) @interpolate(flat) color: vec4<f32>,
}

@vertex
fn vs_shadow(i: ShadowIn) -> ShadowOut {
    var o: ShadowOut;
    let corner = vec2<f32>(f32(i.vertex & 1u), f32(i.vertex >> 1u));
    let inset = i.offset.z > 1.5;
    let origin = i.bounds.xy + select(i.offset.xy, vec2<f32>(0.0), inset);
    let reach = select(max(i.shape.z, 0.0) + 3.0 * max(i.shape.y, 0.0) + 1.0, 0.0, inset);
    let lo = max(origin - reach, i.clip.xy - 1.0);
    let hi = max(
        min(origin + i.bounds.zw + reach, i.clip.xy + i.clip.zw + 1.0),
        lo,
    );
    o.position = to_clip(mix(lo, hi, corner));
    o.bounds = i.bounds;
    o.clip = i.clip;
    o.shape = i.shape;
    o.offset = i.offset;
    o.color = i.color;
    return o;
}

fn error_function(value: vec2<f32>) -> vec2<f32> {
    let s = vec2<f32>(select(1.0, -1.0, value.x < 0.0), select(1.0, -1.0, value.y < 0.0));
    let a = abs(value);
    var x = 1.0 + (0.278393 + (0.230389 + 0.078108 * a * a) * a) * a;
    x *= x;
    return s - s / (x * x);
}

fn blur_along_x(x: f32, y: f32, sigma: f32, corner: f32, half_size: vec2<f32>) -> f32 {
    let delta = min(half_size.y - corner - abs(y), 0.0);
    let curved = half_size.x - corner + sqrt(max(0.0, corner * corner - delta * delta));
    let integral = 0.5
        + 0.5 * error_function((vec2<f32>(x, x) + vec2<f32>(-curved, curved)) * (0.70710678118 / sigma));
    return integral.y - integral.x;
}

fn shadow_alpha(p: vec2<f32>, rect: vec4<f32>, radius: f32, sigma: f32) -> f32 {
    let half_size = rect.zw * 0.5;
    let relative = p - rect.xy - half_size;
    if sigma < HARD_EDGE_SIGMA {
        return clamp(0.5 - box_distance(p, rect, min(radius, min(half_size.x, half_size.y))), 0.0, 1.0);
    }
    let low = relative.y - half_size.y;
    let high = relative.y + half_size.y;
    let start = clamp(-3.0 * sigma, low, high);
    let stop = clamp(3.0 * sigma, low, high);
    let step_size = (stop - start) / 4.0;
    var y = start + step_size * 0.5;
    var alpha = 0.0;
    for (var n = 0; n < 4; n += 1) {
        let gaussian = exp(-(y * y) / (2.0 * sigma * sigma)) / (2.50662827463 * sigma);
        alpha += blur_along_x(relative.x, relative.y - y, sigma, radius, half_size) * gaussian * step_size;
        y += step_size;
    }
    return alpha;
}

@fragment
fn ps_shadow(i: ShadowOut) -> @location(0) vec4<f32> {
    let p = i.position.xy;
    let spread = i.shape.z;
    let size = max(i.bounds.zw + 2.0 * spread, vec2<f32>(0.0));
    let center = i.bounds.xy + i.bounds.zw * 0.5 + i.offset.xy;
    let rect = vec4<f32>(center - size * 0.5, size);
    let radius = min(max(i.shape.x + spread, 0.0), min(size.x, size.y) * 0.5);
    var alpha = shadow_alpha(p, rect, radius, i.shape.y);
    if i.offset.z > 1.5 {
        alpha = clamp(1.0 - alpha, 0.0, 1.0);
    } else if i.offset.z > 0.5 {
        let element_radius = min(max(i.shape.x, 0.0), min(i.bounds.z, i.bounds.w) * 0.5);
        alpha *= clamp(0.5 + box_distance(p, i.bounds, element_radius), 0.0, 1.0);
    }
    let clip_cover = clamp(0.5 - box_distance(p, i.clip, 0.0), 0.0, 1.0);
    return i.color * (alpha * clip_cover * i.shape.w);
}
