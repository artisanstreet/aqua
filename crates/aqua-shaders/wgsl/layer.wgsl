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

@vertex
fn vs_fullscreen(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32(vertex & 1u), f32(vertex >> 1u));
    return vec4<f32>(corner.x * 2.0 - 1.0, 1.0 - corner.y * 2.0, 0.0, 1.0);
}

@fragment
fn ps_layer(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(source, vec2<i32>(position.xy), 0) * frame.opacity;
}

@fragment
fn ps_copy(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(source, vec2<i32>(position.xy + frame.region.xy), 0);
}
