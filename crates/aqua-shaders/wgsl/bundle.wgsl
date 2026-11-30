@group(0) @binding(0) var<uniform> color: vec4<f32>;

@fragment
fn bundle_backdrop() -> @location(0) vec4<f32> {
    return color;
}
