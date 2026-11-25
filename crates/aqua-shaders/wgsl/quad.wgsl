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

fn srgb_encode(value: f32) -> f32 {
    let v = clamp(value, 0.0, 1.0);
    return select(1.055 * pow(v, 1.0 / 2.4) - 0.055, v * 12.92, v <= 0.0031308);
}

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

fn is_identity(xform: vec4<f32>) -> bool {
    return xform.x == 1.0 && xform.y == 0.0 && xform.z == 0.0 && xform.w == 1.0;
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

fn to_local(xform: vec4<f32>, center: vec2<f32>, p: vec2<f32>) -> vec2<f32> {
    if is_identity(xform) {
        return p;
    }
    return center + xform_apply(xform_inverse(xform), p - center);
}

fn covered_reach(xform: vec4<f32>, half_size: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(
        abs(xform.x) * half_size.x + abs(xform.z) * half_size.y,
        abs(xform.y) * half_size.x + abs(xform.w) * half_size.y,
    );
}

struct QuadIn {
    @location(0) bounds: vec4<f32>,
    @location(1) clip: vec4<f32>,
    @location(2) shape: vec4<f32>,
    @location(3) fill: vec4<f32>,
    @location(4) border: vec4<f32>,
    @location(5) gradient: vec4<f32>,
    @location(6) stop_a: vec4<f32>,
    @location(7) stop_b: vec4<f32>,
    @location(8) stop_offsets: vec4<f32>,
    @location(9) xform: vec4<f32>,
    @builtin(vertex_index) vertex: u32,
}

struct QuadOut {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) bounds: vec4<f32>,
    @location(1) @interpolate(flat) clip: vec4<f32>,
    @location(2) @interpolate(flat) shape: vec4<f32>,
    @location(3) @interpolate(flat) fill: vec4<f32>,
    @location(4) @interpolate(flat) border: vec4<f32>,
    @location(5) @interpolate(flat) gradient: vec4<f32>,
    @location(6) @interpolate(flat) stop_a: vec4<f32>,
    @location(7) @interpolate(flat) stop_b: vec4<f32>,
    @location(8) @interpolate(flat) stop_offsets: vec4<f32>,
    @location(9) @interpolate(flat) xform: vec4<f32>,
}

@vertex
fn vs_quad(i: QuadIn) -> QuadOut {
    var o: QuadOut;
    let corner = vec2<f32>(f32(i.vertex & 1u), f32(i.vertex >> 1u));
    let half_size = i.bounds.zw * 0.5;
    let center = i.bounds.xy + half_size;
    let reach = covered_reach(i.xform, half_size);
    let lo = max(center - reach - 1.0, i.clip.xy - 1.0);
    let hi = max(min(center + reach + 1.0, i.clip.xy + i.clip.zw + 1.0), lo);
    o.position = to_clip(mix(lo, hi, corner));
    o.bounds = i.bounds;
    o.clip = i.clip;
    o.shape = i.shape;
    o.fill = i.fill;
    o.border = i.border;
    o.gradient = i.gradient;
    o.stop_a = i.stop_a;
    o.stop_b = i.stop_b;
    o.stop_offsets = i.stop_offsets;
    o.xform = i.xform;
    return o;
}

fn inner_distance(
    p: vec2<f32>,
    bounds: vec4<f32>,
    radius: f32,
    edge: f32,
    outer: f32,
    scale: f32,
) -> f32 {
    let half_size = bounds.zw * 0.5;
    let relative = p - bounds.xy - half_size;
    let offset = abs(relative) - half_size;
    let corner = offset + radius;
    let straight = offset + edge;
    if corner.x <= 0.0 || corner.y <= 0.0 {
        return -max(straight.x, straight.y) * scale;
    }
    if straight.x > 0.0 || straight.y > 0.0 {
        return -1.0;
    }
    return -(outer + edge * scale);
}

fn oklab_to_linear(lab: vec3<f32>) -> vec3<f32> {
    var l = lab.x + 0.3963377774 * lab.y + 0.2158037573 * lab.z;
    var m = lab.x - 0.1055613458 * lab.y - 0.0638541728 * lab.z;
    var s = lab.x - 0.0894841775 * lab.y - 1.2914855480 * lab.z;
    l = l * l * l;
    m = m * m * m;
    s = s * s * s;
    return vec3<f32>(
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    );
}

fn gradient_fill(i: QuadOut, p: vec2<f32>) -> vec4<f32> {
    let axis = i.gradient.zw - i.gradient.xy;
    let length_squared = max(dot(axis, axis), 1.0e-12);
    let t = clamp(dot(p - i.gradient.xy, axis) / length_squared, 0.0, 1.0);
    let span = max(i.stop_offsets.y - i.stop_offsets.x, 1.0e-6);
    let u = clamp((t - i.stop_offsets.x) / span, 0.0, 1.0);
    let lab = mix(i.stop_a, i.stop_b, u);
    let linear_rgb = clamp(oklab_to_linear(lab.xyz), vec3<f32>(0.0), vec3<f32>(1.0));
    let encoded = vec3<f32>(
        srgb_encode(linear_rgb.r),
        srgb_encode(linear_rgb.g),
        srgb_encode(linear_rgb.b),
    );
    return vec4<f32>(encoded * lab.w, lab.w);
}

@fragment
fn ps_quad(i: QuadOut) -> @location(0) vec4<f32> {
    let p = i.position.xy;
    let q = to_local(i.xform, i.bounds.xy + i.bounds.zw * 0.5, p);
    let scale = select(xform_scale(i.xform), 1.0, is_identity(i.xform));
    let radius = i.shape.x;
    let border_width = i.shape.y;
    let edge = select(border_width, -0.5, border_width == 0.0);
    let outer = box_distance(q, i.bounds, radius) * scale;
    let inner = inner_distance(q, i.bounds, radius, edge, outer, scale);
    let fill = select(i.fill, gradient_fill(i, q), i.shape.w > 0.5);
    var color = fill;
    if max(inner, outer) < 0.5 {
        let alpha = i.border.a;
        let blended = vec4<f32>(
            i.border.rgb * alpha + fill.rgb * (1.0 - alpha),
            alpha + fill.a * (1.0 - alpha),
        );
        color = mix(fill, blended, clamp(0.5 - inner, 0.0, 1.0));
    }
    let clip_cover = clamp(0.5 - box_distance(p, i.clip, 0.0), 0.0, 1.0);
    return color * (clamp(0.5 - outer, 0.0, 1.0) * clip_cover * i.shape.z);
}

struct SolidIn {
    @location(0) bounds: vec4<f32>,
    @location(1) fill: vec4<f32>,
    @location(2) color_space: u32,
    @builtin(vertex_index) vertex: u32,
}

struct SolidOut {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) bounds: vec4<f32>,
    @location(1) @interpolate(flat) fill: vec4<f32>,
}

@vertex
fn vs_solid(i: SolidIn) -> SolidOut {
    var o: SolidOut;
    let corner = vec2<f32>(f32(i.vertex & 1u), f32(i.vertex >> 1u));
    o.position = to_clip(i.bounds.xy - 1.0 + corner * (i.bounds.zw + 2.0));
    o.bounds = i.bounds;
    let alpha = clamp(i.fill.w, 0.0, 1.0);
    if i.color_space == 1u {
        o.fill = vec4<f32>(i.fill.rgb * alpha, alpha);
        return o;
    }
    let angle = i.fill.z * 0.017453292519943295;
    let lab = vec3<f32>(i.fill.x, i.fill.y * cos(angle), i.fill.y * sin(angle));
    let rgb = clamp(oklab_to_linear(lab), vec3<f32>(0.0), vec3<f32>(1.0));
    let encoded = vec3<f32>(srgb_encode(rgb.r), srgb_encode(rgb.g), srgb_encode(rgb.b));
    o.fill = vec4<f32>(encoded * alpha, alpha);
    return o;
}

@fragment
fn ps_solid(i: SolidOut) -> @location(0) vec4<f32> {
    return i.fill * clamp(0.5 - box_distance(i.position.xy, i.bounds, 0.0), 0.0, 1.0);
}

struct SrgbaIn {
    @location(0) bounds: vec4<f32>,
    @location(1) fill: vec4<f32>,
    @builtin(vertex_index) vertex: u32,
}

@vertex
fn vs_srgba(i: SrgbaIn) -> SolidOut {
    var o: SolidOut;
    let corner = vec2<f32>(f32(i.vertex & 1u), f32(i.vertex >> 1u));
    o.position = to_clip(i.bounds.xy - 1.0 + corner * (i.bounds.zw + 2.0));
    o.bounds = i.bounds;
    o.fill = vec4<f32>(i.fill.rgb * i.fill.w, i.fill.w);
    return o;
}
