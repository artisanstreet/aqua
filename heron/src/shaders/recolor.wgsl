struct Frame {
    weights: array<vec4<f32>, 4>,
    added: vec4<f32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;

@fragment
fn fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = textureLoad(source, vec2<i32>(position.xy), 0);
    let straight = vec4<f32>(straight_color(pixel), pixel.a);
    var color = frame.added;
    for (var row = 0u; row < 4u; row += 1u) {
        color[row] += dot(frame.weights[row], straight);
    }
    let limited = clamp(color, vec4<f32>(0.0), vec4<f32>(1.0));
    return vec4<f32>(limited.rgb * limited.a, limited.a);
}
