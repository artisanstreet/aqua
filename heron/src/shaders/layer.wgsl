struct Frame {
    offset: vec2<f32>,
    opacity: f32,
}

@group(0) @binding(0) var<uniform> frame: Frame;

@fragment
fn fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(source, vec2<i32>(position.xy + frame.offset), 0) * frame.opacity;
}
