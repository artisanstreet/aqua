@fragment
fn fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let center = vec2<i32>(position.xy);
    let reach = i32(round(max(frame.values[0].x, 0.0)));
    let last = i32(frame.viewport.x) - 1;
    var sum = vec4<f32>(0.0);
    for (var offset = -reach; offset < reach + 1; offset += 1) {
        sum += textureLoad(source, vec2<i32>(clamp(center.x + offset, 0, last), center.y), 0);
    }
    return sum / f32(2 * reach + 1);
}
