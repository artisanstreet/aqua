@group(0) @binding(0) var<uniform> clear_color: vec4<f32>;

@vertex
fn vs_clear(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32(vertex & 1u), f32(vertex >> 1u));
    return vec4<f32>(corner.x * 2.0 - 1.0, 1.0 - corner.y * 2.0, 0.0, 1.0);
}

@fragment
fn ps_clear() -> @location(0) vec4<f32> {
    return clear_color;
}
