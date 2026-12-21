@fragment
fn ps_image_replace_erase(i: ImageOut) -> @location(0) vec4<f32> {
    return vec4<f32>(shade_image(i).weight);
}

@fragment
fn ps_image_replace_add(i: ImageOut) -> @location(0) vec4<f32> {
    let s = shade_image(i);
    return s.color * s.weight;
}
