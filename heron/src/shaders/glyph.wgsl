@group(0) @binding(16) var atlas: texture_2d<f32>;

struct Shaded {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) bounds: vec4<f32>,
    @location(1) @interpolate(flat) texels: vec4<f32>,
    @location(2) @interpolate(flat) clip: vec4<f32>,
    @location(3) @interpolate(flat) color: vec4<f32>,
}

@vertex
fn vs(
    @location(0) bounds: vec4<f32>,
    @location(1) texels: vec4<f32>,
    @location(2) clip: vec4<f32>,
    @location(3) color: vec4<f32>,
    @builtin(vertex_index) vertex: u32,
) -> Shaded {
    let place = bounds.xy + corner_of(vertex) * bounds.zw;
    return Shaded(to_clip(place, frame.viewport), bounds, texels, clip, color);
}

@fragment
fn fs(i: Shaded) -> @location(0) vec4<f32> {
    let p = i.position.xy;
    let scale = i.texels.zw / max(i.bounds.zw, vec2<f32>(1.0e-4));
    let texel = clamp(floor((p - i.bounds.xy) * scale), vec2<f32>(0.0), i.texels.zw - 1.0);
    let coverage = textureLoad(atlas, vec2<i32>(i.texels.xy + texel), 0).r;
    let color = inked(p, i.color);
    return color * (toned(coverage, color) * box_cover(p, i.clip, 0.0));
}
