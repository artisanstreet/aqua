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
@group(0) @binding(16) var store: texture_2d<f32>;

const STORE_SHIFT: u32 = 10u;
const STORE_MASK: u32 = 1023u;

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

fn clip_cover(p: vec2<f32>, clip: vec4<f32>) -> f32 {
    return clamp(0.5 - box_distance(p, clip, 0.0), 0.0, 1.0);
}

fn xform_scale(xform: vec4<f32>) -> f32 {
    return sqrt(abs(xform.x * xform.w - xform.y * xform.z));
}

fn xform_apply(xform: vec4<f32>, v: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(xform.x * v.x + xform.z * v.y, xform.y * v.x + xform.w * v.y);
}

fn xform_inverse(xform: vec4<f32>) -> vec4<f32> {
    let det = xform.x * xform.w - xform.y * xform.z;
    let reciprocal = 1.0 / select(1.0, det, abs(det) > 1.0e-12);
    return vec4<f32>(
        xform.w * reciprocal,
        -xform.y * reciprocal,
        -xform.z * reciprocal,
        xform.x * reciprocal,
    );
}

fn text_ink(p: vec2<f32>, base: vec4<f32>) -> vec4<f32> {
    let params = frame.matrix_rows[3];
    if params.z == 0.0 {
        return base;
    }
    let delta = p - params.xy;
    let axes = frame.matrix_rows[2];
    let uv = vec2<f32>(dot(delta, axes.xy), dot(delta, axes.zw));
    let t = select(uv.x, length(uv), params.z == 2.0);
    return mix(frame.matrix_rows[0], frame.matrix_rows[1], clamp(t, 0.0, 1.0)) * base.a;
}

fn text_luminance(premultiplied: vec4<f32>) -> f32 {
    let straight = select(vec3<f32>(0.0), premultiplied.rgb / premultiplied.a, premultiplied.a > 0.0);
    return dot(straight, vec3<f32>(0.30, 0.59, 0.11));
}

fn tone_alpha(coverage: f32, lum: f32) -> f32 {
    let contrast = frame.values.x;
    let boost = contrast * clamp(4.0 * (0.75 - lum), 0.0, 1.0);
    let alpha = coverage * (boost + 1.0) / (coverage * boost + 1.0);
    let level = frame.region.x * lum + frame.region.y;
    let offset = frame.region.z * lum + frame.region.w;
    return clamp(alpha + alpha * (1.0 - alpha) * (level * alpha + offset), 0.0, 1.0);
}

struct SlugIn {
    @location(0) placement: vec4<f32>,
    @location(1) glyph: vec4<f32>,
    @location(2) bounds: vec4<f32>,
    @location(3) clip: vec4<f32>,
    @location(4) color: vec4<f32>,
    @builtin(vertex_index) vertex: u32,
}

struct SlugOut {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) placement: vec4<f32>,
    @location(1) @interpolate(flat) glyph: vec4<f32>,
    @location(2) @interpolate(flat) bounds: vec4<f32>,
    @location(3) @interpolate(flat) clip: vec4<f32>,
    @location(4) @interpolate(flat) color: vec4<f32>,
}

fn texel(index: u32) -> vec4<f32> {
    return textureLoad(store, vec2<i32>(i32(index & STORE_MASK), i32(index >> STORE_SHIFT)), 0);
}

fn em_to_screen(i: SlugIn, em: vec2<f32>) -> vec2<f32> {
    let xform = vec4<f32>(i.placement.zw, i.glyph.xy);
    return i.placement.xy + xform_apply(xform, em);
}

@vertex
fn vs_slug(i: SlugIn) -> SlugOut {
    var o: SlugOut;
    let corner = vec2<f32>(f32(i.vertex & 1u), f32(i.vertex >> 1u));
    let a = em_to_screen(i, i.bounds.xy);
    let b = em_to_screen(i, vec2<f32>(i.bounds.z, i.bounds.y));
    let c = em_to_screen(i, vec2<f32>(i.bounds.x, i.bounds.w));
    let d = em_to_screen(i, i.bounds.zw);
    var lo = min(min(a, b), min(c, d)) - 1.0;
    var hi = max(max(a, b), max(c, d)) + 1.0;
    lo = max(lo, i.clip.xy - 1.0);
    hi = max(min(hi, i.clip.xy + i.clip.zw + 1.0), lo);
    o.position = to_clip(mix(lo, hi, corner));
    o.placement = i.placement;
    o.glyph = i.glyph;
    o.bounds = i.bounds;
    o.clip = i.clip;
    o.color = i.color;
    return o;
}

fn root_code(y1: f32, y2: f32, y3: f32) -> u32 {
    let shift = (bitcast<u32>(y1) >> 31u)
        | ((bitcast<u32>(y2) >> 31u) << 1u)
        | ((bitcast<u32>(y3) >> 31u) << 2u);
    return (0x2E74u >> shift) & 0x0101u;
}

fn solve_axis(along: vec3<f32>, across: vec3<f32>) -> vec2<f32> {
    let a_across = along.x - 2.0 * along.y + along.z;
    let b_across = along.x - along.y;
    var t1: f32;
    var t2: f32;
    if abs(a_across) < 1.0 / 65536.0 {
        let t = along.x / (2.0 * b_across);
        t1 = t;
        t2 = t;
    } else {
        let discriminant = sqrt(max(b_across * b_across - a_across * along.x, 0.0));
        let reciprocal = 1.0 / a_across;
        t1 = (b_across - discriminant) * reciprocal;
        t2 = (b_across + discriminant) * reciprocal;
    }
    let a = across.x - 2.0 * across.y + across.z;
    let b = across.x - across.y;
    return vec2<f32>((a * t1 - b * 2.0) * t1 + across.x, (a * t2 - b * 2.0) * t2 + across.x);
}

fn scan(glyph: u32, lists_at: u32, sample_point: vec2<f32>, ppem: f32, horizontal: bool) -> vec2<f32> {
    let header_a = texel(glyph + 1u);
    let header_b = texel(glyph + 2u);
    let origin = select(header_b.x, header_a.x, horizontal);
    let per_em = select(header_b.y, header_a.y, horizontal);
    let count = u32(select(header_a.w, header_a.z, horizontal));
    let ranges_at = u32(select(header_b.w, header_b.z, horizontal));
    let coordinate = select(sample_point.x, sample_point.y, horizontal);
    let band_f = floor((coordinate - origin) * per_em);
    let band = select(min(u32(band_f), count - 1u), 0u, band_f < 0.0);
    let range = texel(ranges_at + band);
    let start = u32(range.x);
    let members = u32(range.y);
    var coverage = 0.0;
    var weight = 0.0;
    for (var slot = start; slot < start + members; slot += 1u) {
        let lane = texel(lists_at + (slot >> 2u));
        let lane_index = slot & 3u;
        let curve_at = u32(select(
            select(select(lane.w, lane.z, lane_index == 2u), lane.y, lane_index == 1u),
            lane.x,
            lane_index == 0u,
        ));
        let first = texel(curve_at);
        let second = texel(curve_at + 1u);
        let p1 = first.xy - sample_point;
        let p2 = first.zw - sample_point;
        let p3 = second.xy - sample_point;
        let along = select(vec3<f32>(p1.x, p2.x, p3.x), vec3<f32>(p1.y, p2.y, p3.y), horizontal);
        let across = select(vec3<f32>(p1.y, p2.y, p3.y), vec3<f32>(p1.x, p2.x, p3.x), horizontal);
        let farthest = max(max(across.x, across.y), across.z);
        if farthest * ppem < -0.5 {
            break;
        }
        let code = root_code(along.x, along.y, along.z);
        if code != 0u {
            let roots = solve_axis(along, across) * ppem;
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

fn slug_coverage(glyph: u32, header: vec4<f32>, sample_point: vec2<f32>, ppem: f32) -> f32 {
    let sx = scan(glyph, u32(header.x), sample_point, ppem, true);
    let sy = scan(glyph, u32(header.x), sample_point, ppem, false);
    var coverage_x = sx.x;
    var coverage_y = sy.x;
    let weight_x = sx.y;
    let weight_y = sy.y;
    if header.z > 0.5 {
        coverage_x = 1.0 - abs((abs(coverage_x) % 2.0) - 1.0);
        coverage_y = 1.0 - abs((abs(coverage_y) % 2.0) - 1.0);
    }
    let blended = abs(coverage_x * weight_x + coverage_y * weight_y) / max(weight_x + weight_y, 1.0 / 65536.0);
    return clamp(max(blended, min(abs(coverage_x), abs(coverage_y))), 0.0, 1.0);
}

fn curve_paint(paint: u32, em: vec2<f32>) -> vec4<f32> {
    let header = texel(paint);
    if header.y == 1.0 {
        let color = texel(paint + 6u);
        return vec4<f32>(color.rgb * color.a, color.a);
    }
    let mapping = texel(paint + 1u);
    let p = xform_apply(mapping, em) + texel(paint + 2u).xy;
    let axis = texel(paint + 3u);
    var along = 0.0;
    if u32(header.x) == 2u {
        let delta = axis.zw - axis.xy;
        along = dot(p - axis.xy, delta) / max(dot(delta, delta), 1.0e-20);
    } else if u32(header.x) == 3u {
        let radius = texel(paint + 4u).x;
        let ray = p - axis.zw;
        let focal = axis.zw - axis.xy;
        let a = dot(ray, ray);
        let b = dot(focal, ray);
        let c = dot(focal, focal) - radius * radius;
        along = a / max(-b + sqrt(max(b * b - a * c, 0.0)), 1.0e-20);
    }
    let count = u32(header.y);
    var left = texel(paint + 5u).x;
    var color = texel(paint + 6u);
    for (var index = 1u; index < count; index += 1u) {
        let right = texel(paint + 5u + index * 2u).x;
        let next = texel(paint + 6u + index * 2u);
        if along < right {
            color = mix(color, next, clamp((along - left) / max(right - left, 1.0e-20), 0.0, 1.0));
            break;
        }
        left = right;
        color = next;
    }
    return vec4<f32>(color.rgb * color.a, color.a);
}

@fragment
fn ps_slug(i: SlugOut) -> @location(0) vec4<f32> {
    let p = i.position.xy;
    let xform = vec4<f32>(i.placement.zw, i.glyph.xy);
    let em = xform_apply(xform_inverse(xform), p - i.placement.xy);
    let ppem = xform_scale(xform);
    let margin = 1.0 / max(ppem, 1.0e-4);
    if em.x < i.bounds.x - margin || em.x > i.bounds.z + margin || em.y < i.bounds.y - margin || em.y > i.bounds.w + margin {
        return vec4<f32>(0.0);
    }
    let glyph = u32(i.glyph.z);
    let header = texel(glyph + 3u);
    if header.w > 0.0 {
        let hole = texel(u32(header.w));
        if all(em > hole.xy + margin) && all(em < hole.zw - margin) {
            return vec4<f32>(0.0);
        }
    }
    let coverage = slug_coverage(glyph, header, em, ppem);
    let paint = u32(header.y);
    var color = i.color;
    var toned: f32;
    if paint == 0u {
        if frame.matrix_rows[3].z != 0.0 {
            color = text_ink(p, i.color);
        } else if frame.matrix_rows[1].z > 0.0 {
            let position = (p.x - frame.matrix_rows[1].x) * frame.matrix_rows[1].y;
            let offset = (position - frame.matrix_rows[1].w) / frame.matrix_rows[1].z;
            let strength = smoothstep(0.0, 1.0, 1.0 - abs(2.0 * offset - 1.0));
            let a = color.a;
            let straight = select(vec3<f32>(0.0), color.rgb / a, a > 0.0);
            let mixed = mix(straight, frame.matrix_rows[0].rgb, strength);
            color = vec4<f32>(mixed * a, a);
        }
        toned = tone_alpha(coverage, text_luminance(color));
    } else {
        color *= curve_paint(paint, em);
        toned = coverage;
    }
    return color * (toned * clip_cover(p, i.clip));
}
