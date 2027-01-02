struct Frame {
    region: vec4<f32>,
    viewport: vec2<f32>,
    source_size: vec2<f32>,
    reach: f32,
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(32) var smooth_edges: sampler;

fn tap(position: vec2<f32>, low: vec2<f32>, high: vec2<f32>) -> vec4<f32> {
    let inside = clamp(position, low + 0.5, max(high - 0.5, low + 0.5));
    return textureSampleLevel(source, smooth_edges, inside / frame.source_size, 0.0);
}

fn corners(center: vec2<f32>, reach: vec2<f32>, low: vec2<f32>, high: vec2<f32>) -> vec4<f32> {
    return tap(center - reach, low, high)
        + tap(center + vec2<f32>(reach.x, -reach.y), low, high)
        + tap(center + vec2<f32>(-reach.x, reach.y), low, high)
        + tap(center + reach, low, high);
}

@fragment
fn down(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let ratio = frame.region.zw / frame.viewport;
    let center = frame.region.xy + position.xy * ratio;
    let reach = 0.5 * frame.reach * max(ratio, vec2<f32>(1.0));
    let low = max(frame.region.xy, vec2<f32>(0.0));
    let high = min(frame.region.xy + frame.region.zw, frame.source_size);
    return (tap(center, low, high) * 4.0 + corners(center, reach, low, high)) / 8.0;
}

@fragment
fn up(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let center = position.xy * (frame.source_size / frame.viewport);
    let reach = 0.5 * frame.reach;
    let low = vec2<f32>(0.0);
    let high = frame.source_size;
    let sides = tap(center - vec2<f32>(2.0 * reach, 0.0), low, high)
        + tap(center + vec2<f32>(2.0 * reach, 0.0), low, high)
        + tap(center - vec2<f32>(0.0, 2.0 * reach), low, high)
        + tap(center + vec2<f32>(0.0, 2.0 * reach), low, high);
    return (sides + corners(center, vec2<f32>(reach), low, high) * 2.0) / 12.0;
}
