@group(0) @binding(16) var source: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    return to_clip(corner_of(vertex), vec2<f32>(1.0));
}
