struct Frame {
    viewport: vec2<f32>,
    opacity: f32,
    frame_pad: f32,
    region: vec4<f32>,
    values: vec4<f32>,
    source_size: vec2<f32>,
    texture_index: u32,
    frame_pad2: u32,
    matrix_rows: array<vec4<f32>, 5>,
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(16) var source: texture_2d<f32>;

fn coefficient(index: u32) -> f32 {
    return frame.matrix_rows[index >> 2u][index & 3u];
}

@fragment
fn ps_color_matrix(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = textureLoad(source, vec2<i32>(position.xy), 0);
    let straight = select(vec3<f32>(0.0), pixel.rgb / pixel.a, pixel.a > 0.0);
    let input = vec4<f32>(straight, pixel.a);
    var result = vec4<f32>(0.0);
    for (var row = 0u; row < 4u; row += 1u) {
        let base = row * 5u;
        let weights = vec4<f32>(
            coefficient(base),
            coefficient(base + 1u),
            coefficient(base + 2u),
            coefficient(base + 3u),
        );
        result[row] = clamp(dot(weights, input) + coefficient(base + 4u), 0.0, 1.0);
    }
    return vec4<f32>(result.rgb * result.a, result.a);
}
