struct SubpixelOut {
    @location(0) @blend_src(0) color: vec4<f32>,
    @location(0) @blend_src(1) coverage: vec4<f32>,
}

@fragment
fn ps_glyph_subpixel(i: GlyphOut) -> SubpixelOut {
    let p = i.position.xy;
    let scale = i.texels.zw / max(i.bounds.zw, vec2<f32>(1.0e-4, 1.0e-4));
    let local = clamp(floor((p - i.bounds.xy) * scale), vec2<f32>(0.0), i.texels.zw - 1.0);
    let mask = textureLoad(atlas, vec2<i32>(i.texels.xy + local), 0).rgb;
    let color = text_ink(p, i.color);
    let lum = text_luminance(color);
    let clip = clip_cover(p, i.clip) * color.a;
    let toned = vec3<f32>(
        tone_alpha(mask.r, lum),
        tone_alpha(mask.g, lum),
        tone_alpha(mask.b, lum),
    ) * clip;
    let straight = select(vec3<f32>(0.0), color.rgb / color.a, color.a > 0.0);
    let alpha = max(toned.r, max(toned.g, toned.b));
    var o: SubpixelOut;
    o.color = vec4<f32>(straight * toned, alpha);
    o.coverage = vec4<f32>(toned, alpha);
    return o;
}
