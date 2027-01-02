struct Frame {
    viewport: vec2<f32>,
    origin: vec2<f32>,
    tone: vec4<f32>,
    first: vec4<f32>,
    second: vec4<f32>,
    axes: vec4<f32>,
    contrast: f32,
    ink: u32,
}

@group(0) @binding(0) var<uniform> frame: Frame;

const PLAIN: u32 = 0u;
const RADIAL: u32 = 2u;
const SHIMMER: u32 = 3u;

fn shimmering(p: vec2<f32>, base: vec4<f32>) -> vec4<f32> {
    let along = (p.x - frame.origin.x) * frame.axes.x;
    let offset = (along - frame.axes.z) / frame.axes.y;
    let strength = smoothstep(0.0, 1.0, 1.0 - abs(2.0 * offset - 1.0));
    return vec4<f32>(mix(straight_color(base), frame.first.rgb, strength) * base.a, base.a);
}

fn inked(p: vec2<f32>, base: vec4<f32>) -> vec4<f32> {
    if frame.ink == PLAIN {
        return base;
    }
    if frame.ink == SHIMMER {
        return shimmering(p, base);
    }
    let delta = p - frame.origin;
    let uv = vec2<f32>(dot(delta, frame.axes.xy), dot(delta, frame.axes.zw));
    let t = select(uv.x, length(uv), frame.ink == RADIAL);
    return mix(frame.first, frame.second, clamp(t, 0.0, 1.0)) * base.a;
}

fn toned(coverage: f32, color: vec4<f32>) -> f32 {
    let luminance = dot(straight_color(color), vec3<f32>(0.30, 0.59, 0.11));
    let boost = frame.contrast * clamp(4.0 * (0.75 - luminance), 0.0, 1.0);
    let alpha = coverage * (boost + 1.0) / (coverage * boost + 1.0);
    let level = frame.tone.x * luminance + frame.tone.y;
    let offset = frame.tone.z * luminance + frame.tone.w;
    return clamp(alpha + alpha * (1.0 - alpha) * (level * alpha + offset), 0.0, 1.0);
}
