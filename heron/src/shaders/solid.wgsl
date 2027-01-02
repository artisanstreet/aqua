struct Frame {
    viewport: vec2<f32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;

struct Shaded {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) bounds: vec4<f32>,
    @location(1) @interpolate(flat) fill: vec4<f32>,
}

@vertex
fn vs(@location(0) bounds: vec4<f32>, @location(1) fill: vec4<f32>, @builtin(vertex_index) vertex: u32) -> Shaded {
    let place = bounds.xy - 1.0 + corner_of(vertex) * (bounds.zw + 2.0);
    return Shaded(to_clip(place, frame.viewport), bounds, fill);
}

@fragment
fn fs(i: Shaded) -> @location(0) vec4<f32> {
    return i.fill * box_cover(i.position.xy, i.bounds, 0.0);
}
