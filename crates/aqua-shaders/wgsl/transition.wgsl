@group(0) @binding(16) var previous: texture_2d<f32>;
@group(0) @binding(0) var<uniform> parameters: array<vec4<f32>,3>;

@fragment
fn transition(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let old = textureLoad(previous, vec2<i32>(position.xy), 0);
    let uv = position.xy / parameters[0].xy;
    let progress = parameters[0].z;
    let band = parameters[0].w;
    let tint = parameters[1];
    let t = (uv.x + uv.y) * 0.5;
    let edge = mix(-band, 1.0 + band, progress);
    var keep_old: f32;
    var strength: f32;
    if parameters[2].x < 1.0 {
        keep_old = smoothstep(edge - band * 0.5, edge + band * 0.5, t);
        strength = (1.0 - abs(1.0 - 2.0 * keep_old)) * tint.a;
    } else {
        keep_old = smoothstep(edge - 0.008, edge + 0.008, t);
        let offset = (t - edge) / max(band, 0.0001) + 0.5;
        let lobe = clamp(min(offset, 1.0-offset) / 0.4, 0.0, 1.0);
        strength = tint.a * lobe * lobe * (3.0 - 2.0*lobe);
    }
    return vec4<f32>(old.rgb*(1.0-strength)*keep_old+tint.rgb*strength, 1.0-(1.0-strength)*(1.0-keep_old));
}
