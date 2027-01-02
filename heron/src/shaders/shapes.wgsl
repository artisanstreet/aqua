fn corner_of(vertex: u32) -> vec2<f32> {
    return vec2<f32>(f32(vertex & 1u), f32(vertex >> 1u));
}

fn to_clip(pixel: vec2<f32>, viewport: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(pixel.x / viewport.x * 2.0 - 1.0, 1.0 - pixel.y / viewport.y * 2.0, 0.0, 1.0);
}

fn covering(vertex: u32, low: vec2<f32>, high: vec2<f32>, clip: vec4<f32>) -> vec2<f32> {
    let near = max(low, clip.xy - 1.0);
    let far = max(min(high, clip.xy + clip.zw + 1.0), near);
    return mix(near, far, corner_of(vertex));
}

fn box_distance(p: vec2<f32>, bounds: vec4<f32>, radius: f32) -> f32 {
    let half_size = bounds.zw * 0.5;
    let q = abs(p - bounds.xy - half_size) - half_size + radius;
    if radius == 0.0 {
        return max(q.x, q.y);
    }
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

fn box_cover(p: vec2<f32>, bounds: vec4<f32>, radius: f32) -> f32 {
    return clamp(0.5 - box_distance(p, bounds, radius), 0.0, 1.0);
}

fn is_identity(linear: vec4<f32>) -> bool {
    return linear.x == 1.0 && linear.y == 0.0 && linear.z == 0.0 && linear.w == 1.0;
}

fn determinant(linear: vec4<f32>) -> f32 {
    return linear.x * linear.w - linear.y * linear.z;
}

fn scale_of(linear: vec4<f32>) -> f32 {
    return sqrt(abs(determinant(linear)));
}

fn applied(linear: vec4<f32>, v: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(linear.x * v.x + linear.z * v.y, linear.y * v.x + linear.w * v.y);
}

fn inverse_of(linear: vec4<f32>) -> vec4<f32> {
    let size = determinant(linear);
    let reciprocal = 1.0 / select(1.0, size, abs(size) > 1.0e-12);
    return vec4<f32>(linear.w, -linear.y, -linear.z, linear.x) * reciprocal;
}

fn to_local(linear: vec4<f32>, center: vec2<f32>, p: vec2<f32>) -> vec2<f32> {
    if is_identity(linear) {
        return p;
    }
    return center + applied(inverse_of(linear), p - center);
}

fn reach_of(linear: vec4<f32>, half_size: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(
        abs(linear.x) * half_size.x + abs(linear.z) * half_size.y,
        abs(linear.y) * half_size.x + abs(linear.w) * half_size.y,
    );
}

fn straight_color(premultiplied: vec4<f32>) -> vec3<f32> {
    return select(vec3<f32>(0.0), premultiplied.rgb / premultiplied.a, premultiplied.a > 0.0);
}
