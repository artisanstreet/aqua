struct Parameters {
    frame: vec4<f32>,
    color: vec4<f32>,
}

@group(0) @binding(0) var<uniform> parameters: Parameters;

@fragment
fn bundle_backdrop() -> @location(0) vec4<f32> {
    return parameters.color;
}
