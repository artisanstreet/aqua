struct Frame {
    values: array<vec4<f32>, 16>,
    viewport: vec2<f32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;
