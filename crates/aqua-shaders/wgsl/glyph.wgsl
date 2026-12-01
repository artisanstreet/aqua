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
@group(0) @binding(16) var atlas: texture_2d<f32>;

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

struct GlyphIn {
    @location(0) bounds: vec4<f32>,
    @location(1) texels: vec4<f32>,
    @location(2) clip: vec4<f32>,
    @location(3) color: vec4<f32>,
    @builtin(vertex_index) vertex: u32,
}

struct GlyphOut {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) bounds: vec4<f32>,
    @location(1) @interpolate(flat) texels: vec4<f32>,
    @location(2) @interpolate(flat) clip: vec4<f32>,
    @location(3) @interpolate(flat) color: vec4<f32>,
}

@vertex
fn vs_glyph(i: GlyphIn) -> GlyphOut {
    var o: GlyphOut;
    let corner = vec2<f32>(f32(i.vertex & 1u), f32(i.vertex >> 1u));
    o.position = to_clip(i.bounds.xy + corner * i.bounds.zw);
    o.bounds = i.bounds;
    o.texels = i.texels;
    o.clip = i.clip;
    o.color = i.color;
    return o;
}

@fragment
fn ps_glyph(i: GlyphOut) -> @location(0) vec4<f32> {
    let p = i.position.xy;
    let scale = i.texels.zw / max(i.bounds.zw, vec2<f32>(1.0e-4, 1.0e-4));
    let local = clamp(floor((p - i.bounds.xy) * scale), vec2<f32>(0.0), i.texels.zw - 1.0);
    let coverage = textureLoad(atlas, vec2<i32>(i.texels.xy + local), 0).r;
    let toned = tone_alpha(coverage, text_luminance(i.color));
    return i.color * (toned * clip_cover(p, i.clip));
}

struct SubpixelOut {
    @location(0) @blend_src(0) color: vec4<f32>,
    @location(0) @blend_src(1) coverage: vec4<f32>,
}

@fragment
fn ps_glyph_subpixel(i: GlyphOut) -> SubpixelOut {
    let p = i.position.xy;
    let scale = i.texels.zw / max(i.bounds.zw, vec2<f32>(1.0e-4, 1.0e-4));
    let local = clamp(floor((p - i.bounds.xy) * scale), vec2<f32>(0.0), i.texels.zw - 1.0);
    let mask = textureLoad(atlas, vec2<i32>(i.texels.xy + local), 0).rgb;
    let lum = text_luminance(i.color);
    let clip = clip_cover(p, i.clip) * i.color.a;
    let toned = vec3<f32>(
        tone_alpha(mask.r, lum),
        tone_alpha(mask.g, lum),
        tone_alpha(mask.b, lum),
    ) * clip;
    let straight = select(vec3<f32>(0.0), i.color.rgb / i.color.a, i.color.a > 0.0);
    let alpha = max(toned.r, max(toned.g, toned.b));
    var o: SubpixelOut;
    o.color = vec4<f32>(straight * toned, alpha);
    o.coverage = vec4<f32>(toned, alpha);
    return o;
}
