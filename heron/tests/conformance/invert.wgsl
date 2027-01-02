@fragment
fn fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = textureLoad(source, vec2<i32>(position.xy), 0);
    let straight = straight_color(pixel);
    let flipped = mix(straight, 1.0 - straight, clamp(frame.values[0].x, 0.0, 1.0));
    return vec4<f32>(flipped * pixel.a, pixel.a);
}
