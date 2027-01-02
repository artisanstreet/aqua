struct Swapped {
    @location(0) @blend_src(0) color: vec4<f32>,
    @location(0) @blend_src(1) weight: vec4<f32>,
}

@fragment
fn replacing(i: Shaded) -> Swapped {
    let q = to_local(i.linear, i.bounds.xy + i.bounds.zw * 0.5, i.position.xy);
    let uv = (q - i.bounds.xy) / max(i.bounds.zw, vec2<f32>(1.0e-4));
    let cover = cover_of(i, q);
    return Swapped(color_at(i.texels.xy + uv * i.texels.zw - 0.5, i.texels) * cover, vec4<f32>(cover));
}
