@group(0) @binding(18) var destination: texture_2d<f32>;

@fragment
fn ps_image_replace_sampled(i: ImageOut) -> @location(0) vec4<f32> {
    let s = shade_image(i);
    let previous = textureLoad(destination, vec2<i32>(i.position.xy), 0);
    return s.color * s.weight + previous * (1.0 - s.weight);
}
