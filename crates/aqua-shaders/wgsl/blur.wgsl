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
@group(0) @binding(16) var source: texture_2d<f32>;
@group(0) @binding(32) var linear_clamp: sampler;

fn tap(position: vec2<f32>, low: vec2<f32>, high: vec2<f32>) -> vec4<f32> {
    let clamped = clamp(position, low + 0.5, max(high - 0.5, low + 0.5));
    return textureSampleLevel(source, linear_clamp, clamped / frame.source_size, 0.0);
}

@fragment
fn ps_blur_down(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let ratio = frame.region.zw / frame.viewport;
    let center = frame.region.xy + position.xy * ratio;
    let reach = 0.5 * frame.values.x * max(ratio, vec2<f32>(1.0));
    let low = max(frame.region.xy, vec2<f32>(0.0));
    let high = min(frame.region.xy + frame.region.zw, frame.source_size);
    var sum = tap(center, low, high) * 4.0;
    sum += tap(center + vec2<f32>(-reach.x, -reach.y), low, high);
    sum += tap(center + vec2<f32>(reach.x, -reach.y), low, high);
    sum += tap(center + vec2<f32>(-reach.x, reach.y), low, high);
    sum += tap(center + vec2<f32>(reach.x, reach.y), low, high);
    return sum / 8.0;
}

@fragment
fn ps_blur_up(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let center = position.xy * (frame.source_size / frame.viewport);
    let reach = 0.5 * frame.values.x;
    let low = vec2<f32>(0.0, 0.0);
    let high = frame.source_size;
    var sum = tap(center + vec2<f32>(-2.0 * reach, 0.0), low, high);
    sum += tap(center + vec2<f32>(2.0 * reach, 0.0), low, high);
    sum += tap(center + vec2<f32>(0.0, -2.0 * reach), low, high);
    sum += tap(center + vec2<f32>(0.0, 2.0 * reach), low, high);
    sum += tap(center + vec2<f32>(-reach, -reach), low, high) * 2.0;
    sum += tap(center + vec2<f32>(reach, -reach), low, high) * 2.0;
    sum += tap(center + vec2<f32>(-reach, reach), low, high) * 2.0;
    sum += tap(center + vec2<f32>(reach, reach), low, high) * 2.0;
    return sum / 12.0;
}
