struct Frame {
    viewport: vec2<f32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;

struct Box {
    @location(0) bounds: vec4<f32>,
    @location(1) clip: vec4<f32>,
    @location(2) fill: vec4<f32>,
    @location(3) border: vec4<f32>,
    @location(4) axis: vec4<f32>,
    @location(5) first: vec4<f32>,
    @location(6) second: vec4<f32>,
    @location(7) linear: vec4<f32>,
    @location(8) stops: vec2<f32>,
    @location(9) radius: f32,
    @location(10) border_width: f32,
    @location(11) opacity: f32,
    @location(12) has_gradient: u32,
    @builtin(vertex_index) vertex: u32,
}

struct Shaded {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) bounds: vec4<f32>,
    @location(1) @interpolate(flat) clip: vec4<f32>,
    @location(2) @interpolate(flat) fill: vec4<f32>,
    @location(3) @interpolate(flat) border: vec4<f32>,
    @location(4) @interpolate(flat) axis: vec4<f32>,
    @location(5) @interpolate(flat) first: vec4<f32>,
    @location(6) @interpolate(flat) second: vec4<f32>,
    @location(7) @interpolate(flat) linear: vec4<f32>,
    @location(8) @interpolate(flat) stops: vec2<f32>,
    @location(9) @interpolate(flat) radius: f32,
    @location(10) @interpolate(flat) border_width: f32,
    @location(11) @interpolate(flat) opacity: f32,
    @location(12) @interpolate(flat) has_gradient: u32,
}

@vertex
fn vs(i: Box) -> Shaded {
    let half_size = i.bounds.zw * 0.5;
    let center = i.bounds.xy + half_size;
    let reach = reach_of(i.linear, half_size) + 1.0;
    let place = covering(i.vertex, center - reach, center + reach, i.clip);
    return Shaded(
        to_clip(place, frame.viewport), i.bounds, i.clip, i.fill, i.border, i.axis, i.first, i.second,
        i.linear, i.stops, i.radius, i.border_width, i.opacity, i.has_gradient,
    );
}

fn inner_distance(i: Shaded, p: vec2<f32>, edge: f32, outer: f32, scale: f32) -> f32 {
    let half_size = i.bounds.zw * 0.5;
    let offset = abs(p - i.bounds.xy - half_size) - half_size;
    let corner = offset + i.radius;
    let straight = offset + edge;
    if corner.x <= 0.0 || corner.y <= 0.0 {
        return -max(straight.x, straight.y) * scale;
    }
    if straight.x > 0.0 || straight.y > 0.0 {
        return -1.0;
    }
    return -(outer + edge * scale);
}

fn gradient_at(i: Shaded, p: vec2<f32>) -> vec4<f32> {
    let along = i.axis.zw - i.axis.xy;
    let t = clamp(dot(p - i.axis.xy, along) / max(dot(along, along), 1.0e-12), 0.0, 1.0);
    let span = max(i.stops.y - i.stops.x, 1.0e-6);
    let lab = mix(i.first, i.second, clamp((t - i.stops.x) / span, 0.0, 1.0));
    return vec4<f32>(srgb_of(lab.xyz) * lab.w, lab.w);
}

@fragment
fn fs(i: Shaded) -> @location(0) vec4<f32> {
    let p = i.position.xy;
    let q = to_local(i.linear, i.bounds.xy + i.bounds.zw * 0.5, p);
    let scale = select(scale_of(i.linear), 1.0, is_identity(i.linear));
    let edge = select(i.border_width, -0.5, i.border_width == 0.0);
    let outer = box_distance(q, i.bounds, i.radius) * scale;
    let inner = inner_distance(i, q, edge, outer, scale);
    let fill = select(i.fill, gradient_at(i, q), i.has_gradient == 1u);
    var color = fill;
    if max(inner, outer) < 0.5 {
        let bordered = vec4<f32>(i.border.rgb, 1.0) * i.border.a + fill * (1.0 - i.border.a);
        color = mix(fill, bordered, clamp(0.5 - inner, 0.0, 1.0));
    }
    return color * (clamp(0.5 - outer, 0.0, 1.0) * box_cover(p, i.clip, 0.0) * i.opacity);
}
