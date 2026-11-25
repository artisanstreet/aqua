enable dual_source_blending;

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
@group(0) @binding(16) var page: texture_2d<f32>;
@group(0) @binding(17) var mask_page: texture_2d<f32>;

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

struct ImageIn {
    @location(0) bounds: vec4<f32>,
    @location(1) texels: vec4<f32>,
    @location(2) clip: vec4<f32>,
    @location(3) params: vec4<f32>,
    @location(4) xform: vec4<f32>,
    @builtin(vertex_index) vertex: u32,
}

struct ImageOut {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) bounds: vec4<f32>,
    @location(1) @interpolate(flat) texels: vec4<f32>,
    @location(2) @interpolate(flat) clip: vec4<f32>,
    @location(3) @interpolate(flat) params: vec4<f32>,
    @location(4) @interpolate(flat) xform: vec4<f32>,
    @location(5) @interpolate(flat) mask: vec4<f32>,
}

@vertex
fn vs_image(i: ImageIn) -> ImageOut {
    var o: ImageOut;
    let masked = i.params.w > 0.5;
    let xform = select(i.xform, vec4<f32>(1.0, 0.0, 0.0, 1.0), masked);
    let corner = vec2<f32>(f32(i.vertex & 1u), f32(i.vertex >> 1u));
    let half_size = i.bounds.zw * 0.5;
    let center = i.bounds.xy + half_size;
    let reach = covered_reach(xform, half_size);
    let lo = max(center - reach - 1.0, i.clip.xy - 1.0);
    let hi = max(min(center + reach + 1.0, i.clip.xy + i.clip.zw + 1.0), lo);
    o.position = to_clip(mix(lo, hi, corner));
    o.bounds = i.bounds;
    o.texels = i.texels;
    o.clip = i.clip;
    o.params = i.params;
    o.xform = xform;
    o.mask = select(vec4<f32>(0.0), i.xform, masked);
    return o;
}

fn mask_cover(p: vec2<f32>, mask: vec4<f32>) -> f32 {
    let shifted = p * mask.zw + mask.xy - 0.5;
    let base = floor(shifted);
    let f = shifted - base;
    let a = textureLoad(mask_page, vec2<i32>(base), 0).r;
    let b = textureLoad(mask_page, vec2<i32>(base + vec2<f32>(1.0, 0.0)), 0).r;
    let c = textureLoad(mask_page, vec2<i32>(base + vec2<f32>(0.0, 1.0)), 0).r;
    let d = textureLoad(mask_page, vec2<i32>(base + vec2<f32>(1.0, 1.0)), 0).r;
    return mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
}

fn fetch(texel: vec2<f32>, region: vec4<f32>) -> vec4<f32> {
    let clamped = clamp(texel, region.xy, region.xy + region.zw - 1.0);
    return textureLoad(page, vec2<i32>(clamped), 0);
}

struct ShadedImage {
    color: vec4<f32>,
    weight: f32,
}

fn shade_image(i: ImageOut) -> ShadedImage {
    let p = i.position.xy;
    let radius = i.params.x;
    let opacity_factor = i.params.y;
    let clip_radius = i.params.z;
    let q = to_local(i.xform, i.bounds.xy + i.bounds.zw * 0.5, p);
    let scale = select(xform_scale(i.xform), 1.0, is_identity(i.xform));
    var cover = clamp(0.5 - box_distance(q, i.bounds, radius) * scale, 0.0, 1.0)
        * clamp(0.5 - box_distance(p, i.clip, clip_radius), 0.0, 1.0);
    let uv = (q - i.bounds.xy) / max(i.bounds.zw, vec2<f32>(1.0e-4, 1.0e-4));
    let position = i.texels.xy + uv * i.texels.zw;
    let shifted = position - 0.5;
    let base = floor(shifted);
    let f = shifted - base;
    let a = fetch(base, i.texels);
    let b = fetch(base + vec2<f32>(1.0, 0.0), i.texels);
    let c = fetch(base + vec2<f32>(0.0, 1.0), i.texels);
    let d = fetch(base + vec2<f32>(1.0, 1.0), i.texels);
    let color = mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
    if i.params.w > 0.5 {
        cover *= mask_cover(p, i.mask);
    }
    return ShadedImage(color, cover * opacity_factor);
}

@fragment
fn ps_image(i: ImageOut) -> @location(0) vec4<f32> {
    let s = shade_image(i);
    return s.color * s.weight;
}

struct ReplaceOut {
    @location(0) @blend_src(0) color: vec4<f32>,
    @location(0) @blend_src(1) weight: vec4<f32>,
}

@fragment
fn ps_image_replace(i: ImageOut) -> ReplaceOut {
    let s = shade_image(i);
    var o: ReplaceOut;
    o.color = s.color * s.weight;
    o.weight = vec4<f32>(s.weight);
    return o;
}
