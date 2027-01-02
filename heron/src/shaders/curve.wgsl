@group(0) @binding(16) var store: texture_2d<f32>;

const STORE_SHIFT: u32 = 10u;
const STORE_MASK: u32 = 1023u;
const LINEAR: u32 = 2u;
const RADIAL_PAINT: u32 = 3u;
const TINY: f32 = 1.0e-20;

struct Shaded {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) linear: vec4<f32>,
    @location(1) @interpolate(flat) bounds: vec4<f32>,
    @location(2) @interpolate(flat) clip: vec4<f32>,
    @location(3) @interpolate(flat) color: vec4<f32>,
    @location(4) @interpolate(flat) origin: vec2<f32>,
    @location(5) @interpolate(flat) glyph: u32,
}

@vertex
fn vs(
    @location(0) linear: vec4<f32>,
    @location(1) bounds: vec4<f32>,
    @location(2) clip: vec4<f32>,
    @location(3) color: vec4<f32>,
    @location(4) origin: vec2<f32>,
    @location(5) glyph: u32,
    @builtin(vertex_index) vertex: u32,
) -> Shaded {
    let a = applied(linear, bounds.xy);
    let b = applied(linear, bounds.zy);
    let c = applied(linear, bounds.xw);
    let d = applied(linear, bounds.zw);
    let low = origin + min(min(a, b), min(c, d)) - 1.0;
    let high = origin + max(max(a, b), max(c, d)) + 1.0;
    let place = covering(vertex, low, high, clip);
    return Shaded(to_clip(place, frame.viewport), linear, bounds, clip, color, origin, glyph);
}

fn texel(index: u32) -> vec4<f32> {
    return textureLoad(store, vec2<i32>(i32(index & STORE_MASK), i32(index >> STORE_SHIFT)), 0);
}

fn root_code(y: vec3<f32>) -> u32 {
    let shift = (bitcast<u32>(y.x) >> 31u)
        | ((bitcast<u32>(y.y) >> 31u) << 1u)
        | ((bitcast<u32>(y.z) >> 31u) << 2u);
    return (0x2E74u >> shift) & 0x0101u;
}

fn crossings(along: vec3<f32>, across: vec3<f32>) -> vec2<f32> {
    let bend = along.x - 2.0 * along.y + along.z;
    let slope = along.x - along.y;
    var t = vec2<f32>(along.x / (2.0 * slope));
    if abs(bend) >= 1.0 / 65536.0 {
        let root = sqrt(max(slope * slope - bend * along.x, 0.0));
        t = vec2<f32>(slope - root, slope + root) * (1.0 / bend);
    }
    let a = across.x - 2.0 * across.y + across.z;
    let b = across.x - across.y;
    return (a * t - b * 2.0) * t + across.x;
}

fn crossed(glyph: u32, lists: u32, at: vec2<f32>, size: f32, rows: bool) -> vec2<f32> {
    let bands = select(texel(glyph + 2u).xy, texel(glyph + 1u).xy, rows);
    let counts = select(texel(glyph + 1u).ww, texel(glyph + 1u).zz, rows);
    let ranges = select(texel(glyph + 2u).ww, texel(glyph + 2u).zz, rows);
    let place = floor((select(at.x, at.y, rows) - bands.x) * bands.y);
    let band = select(min(u32(place), u32(counts.x) - 1u), 0u, place < 0.0);
    let range = texel(u32(ranges.x) + band);
    let start = u32(range.x);
    let end = start + u32(range.y);
    var coverage = 0.0;
    var weight = 0.0;
    for (var slot = start; slot < end; slot += 1u) {
        let curve = u32(texel(lists + (slot >> 2u))[slot & 3u]);
        let first = texel(curve) - at.xyxy;
        let last = texel(curve + 1u).xy - at;
        let xs = vec3<f32>(first.x, first.z, last.x);
        let ys = vec3<f32>(first.y, first.w, last.y);
        let along = select(xs, ys, rows);
        let across = select(ys, xs, rows);
        if max(max(across.x, across.y), across.z) * size < -0.5 {
            break;
        }
        let code = root_code(along);
        if code != 0u {
            let roots = crossings(along, across) * size;
            if (code & 1u) != 0u {
                coverage += clamp(roots.x + 0.5, 0.0, 1.0);
                weight = max(weight, clamp(1.0 - abs(roots.x) * 2.0, 0.0, 1.0));
            }
            if code > 1u {
                coverage -= clamp(roots.y + 0.5, 0.0, 1.0);
                weight = max(weight, clamp(1.0 - abs(roots.y) * 2.0, 0.0, 1.0));
            }
        }
    }
    return vec2<f32>(coverage, weight);
}

fn curve_cover(glyph: u32, header: vec4<f32>, at: vec2<f32>, size: f32) -> f32 {
    let x = crossed(glyph, u32(header.x), at, size, true);
    let y = crossed(glyph, u32(header.x), at, size, false);
    let wound = vec2<f32>(x.x, y.x);
    let parity = 1.0 - abs((abs(wound) % vec2<f32>(2.0)) - 1.0);
    let coverage = select(wound, parity, header.z > 0.5);
    let weight = vec2<f32>(x.y, y.y);
    let blended = abs(dot(coverage, weight)) / max(weight.x + weight.y, 1.0 / 65536.0);
    return clamp(max(blended, min(abs(coverage.x), abs(coverage.y))), 0.0, 1.0);
}

fn along_paint(paint: u32, em: vec2<f32>) -> f32 {
    let kind = u32(texel(paint).x);
    let p = applied(texel(paint + 1u), em) + texel(paint + 2u).xy;
    let axis = texel(paint + 3u);
    let delta = axis.zw - axis.xy;
    if kind == LINEAR {
        return dot(p - axis.xy, delta) / max(dot(delta, delta), TINY);
    }
    if kind == RADIAL_PAINT {
        let radius = texel(paint + 4u).x;
        let ray = p - axis.zw;
        let a = dot(ray, ray);
        let b = dot(delta, ray);
        let c = dot(delta, delta) - radius * radius;
        return a / max(sqrt(max(b * b - a * c, 0.0)) - b, TINY);
    }
    return 0.0;
}

fn paint_at(paint: u32, em: vec2<f32>) -> vec4<f32> {
    let stops = u32(texel(paint).y);
    let along = along_paint(paint, em);
    var left = texel(paint + 5u).x;
    var color = texel(paint + 6u);
    for (var n = 1u; n < stops; n += 1u) {
        let right = texel(paint + 5u + n * 2u).x;
        let next = texel(paint + 6u + n * 2u);
        if along < right {
            color = mix(color, next, clamp((along - left) / max(right - left, TINY), 0.0, 1.0));
            break;
        }
        left = right;
        color = next;
    }
    return vec4<f32>(color.rgb * color.a, color.a);
}

fn in_hole(hole: u32, em: vec2<f32>, margin: f32) -> bool {
    if hole == 0u {
        return false;
    }
    let box = texel(hole);
    return all(em > box.xy + margin) && all(em < box.zw - margin);
}

@fragment
fn fs(i: Shaded) -> @location(0) vec4<f32> {
    let p = i.position.xy;
    let em = applied(inverse_of(i.linear), p - i.origin);
    let size = scale_of(i.linear);
    let margin = 1.0 / max(size, 1.0e-4);
    let header = texel(i.glyph + 3u);
    let outside = any(em < i.bounds.xy - margin) || any(em > i.bounds.zw + margin);
    if outside || in_hole(u32(header.w), em, margin) {
        return vec4<f32>(0.0);
    }
    let coverage = curve_cover(i.glyph, header, em, size);
    let clipped = box_cover(p, i.clip, 0.0);
    let paint = u32(header.y);
    if paint != 0u {
        return i.color * paint_at(paint, em) * (coverage * clipped);
    }
    let color = inked(p, i.color);
    return color * (toned(coverage, color) * clipped);
}
