struct CustomOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_custom(@builtin(vertex_index) vertex: u32) -> CustomOut {
    let corner = vec2<f32>(f32(vertex & 1u), f32(vertex >> 1u));
    var o: CustomOut;
    o.position = vec4<f32>(corner.x * 2.0 - 1.0, 1.0 - corner.y * 2.0, 0.0, 1.0);
    o.uv = corner;
    return o;
}
