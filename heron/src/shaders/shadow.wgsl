struct Frame {
    viewport: vec2<f32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;

const HARD_EDGE: f32 = 0.05;
const OUTSIDE: u32 = 1u;
const INSET: u32 = 2u;

struct Shadow {
    @location(0) bounds: vec4<f32>,
    @location(1) clip: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) offset: vec2<f32>,
    @location(4) radius: f32,
    @location(5) sigma: f32,
    @location(6) spread: f32,
    @location(7) opacity: f32,
    @location(8) cast: u32,
    @builtin(vertex_index) vertex: u32,
}

struct Shaded {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) bounds: vec4<f32>,
    @location(1) @interpolate(flat) clip: vec4<f32>,
    @location(2) @interpolate(flat) color: vec4<f32>,
    @location(3) @interpolate(flat) offset: vec2<f32>,
    @location(4) @interpolate(flat) radius: f32,
    @location(5) @interpolate(flat) sigma: f32,
    @location(6) @interpolate(flat) spread: f32,
    @location(7) @interpolate(flat) opacity: f32,
    @location(8) @interpolate(flat) cast: u32,
}

@vertex
fn vs(i: Shadow) -> Shaded {
    let inset = i.cast == INSET;
    let origin = i.bounds.xy + select(i.offset, vec2<f32>(0.0), inset);
    let reach = select(max(i.spread, 0.0) + 3.0 * max(i.sigma, 0.0) + 1.0, 0.0, inset);
    let place = covering(i.vertex, origin - reach, origin + i.bounds.zw + reach, i.clip);
    return Shaded(
        to_clip(place, frame.viewport), i.bounds, i.clip, i.color, i.offset, i.radius, i.sigma, i.spread,
        i.opacity, i.cast,
    );
}

fn error_function(value: vec2<f32>) -> vec2<f32> {
    let s = select(vec2<f32>(1.0), vec2<f32>(-1.0), value < vec2<f32>(0.0));
    let a = abs(value);
    let x = 1.0 + (0.278393 + (0.230389 + 0.078108 * a * a) * a) * a;
    let square = x * x;
    return s - s / (square * square);
}

fn blurred_along_x(x: f32, y: f32, sigma: f32, corner: f32, half_size: vec2<f32>) -> f32 {
    let delta = min(half_size.y - corner - abs(y), 0.0);
    let curved = half_size.x - corner + sqrt(max(0.0, corner * corner - delta * delta));
    let integral = 0.5 + 0.5 * error_function(vec2<f32>(x - curved, x + curved) * (0.70710678118 / sigma));
    return integral.y - integral.x;
}

fn darkness(p: vec2<f32>, rect: vec4<f32>, radius: f32, sigma: f32) -> f32 {
    if sigma < HARD_EDGE {
        return box_cover(p, rect, radius);
    }
    let half_size = rect.zw * 0.5;
    let relative = p - rect.xy - half_size;
    let low = relative.y - half_size.y;
    let high = relative.y + half_size.y;
    let start = clamp(-3.0 * sigma, low, high);
    let step_size = (clamp(3.0 * sigma, low, high) - start) / 4.0;
    var alpha = 0.0;
    for (var n = 0; n < 4; n += 1) {
        let y = start + step_size * (f32(n) + 0.5);
        let weight = exp(-(y * y) / (2.0 * sigma * sigma)) / (2.50662827463 * sigma);
        alpha += blurred_along_x(relative.x, relative.y - y, sigma, radius, half_size) * weight * step_size;
    }
    return alpha;
}

@fragment
fn fs(i: Shaded) -> @location(0) vec4<f32> {
    let p = i.position.xy;
    let size = max(i.bounds.zw + 2.0 * i.spread, vec2<f32>(0.0));
    let center = i.bounds.xy + i.bounds.zw * 0.5 + i.offset;
    let radius = min(max(i.radius + i.spread, 0.0), min(size.x, size.y) * 0.5);
    var alpha = darkness(p, vec4<f32>(center - size * 0.5, size), radius, i.sigma);
    if i.cast == INSET {
        alpha = clamp(1.0 - alpha, 0.0, 1.0);
    } else if i.cast == OUTSIDE {
        let own = min(max(i.radius, 0.0), min(i.bounds.z, i.bounds.w) * 0.5);
        alpha *= clamp(0.5 + box_distance(p, i.bounds, own), 0.0, 1.0);
    }
    return i.color * (alpha * box_cover(p, i.clip, 0.0) * i.opacity);
}
