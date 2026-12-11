struct ReplaceOut {
    @location(0) @blend_src(0) color: vec4<f32>,
    @location(0) @blend_src(1) weight: vec4<f32>,
}

@fragment
fn ps_image_replace(i: ImageOut) -> ReplaceOut {
    let s = shade_image(i);
    var o: ReplaceOut;
    o.color = s.color * s.weight;
    o.weight = vec4<f32>(s.weight);
    return o;
}
