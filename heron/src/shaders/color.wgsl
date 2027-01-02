fn srgb_encoded(value: f32) -> f32 {
    let v = clamp(value, 0.0, 1.0);
    return select(1.055 * pow(v, 1.0 / 2.4) - 0.055, v * 12.92, v <= 0.0031308);
}

fn srgb_of(lab: vec3<f32>) -> vec3<f32> {
    let root = vec3<f32>(
        lab.x + 0.3963377774 * lab.y + 0.2158037573 * lab.z,
        lab.x - 0.1055613458 * lab.y - 0.0638541728 * lab.z,
        lab.x - 0.0894841775 * lab.y - 1.2914855480 * lab.z,
    );
    let cone = root * root * root;
    return vec3<f32>(
        srgb_encoded(dot(cone, vec3<f32>(4.0767416621, -3.3077115913, 0.2309699292))),
        srgb_encoded(dot(cone, vec3<f32>(-1.2684380046, 2.6097574011, -0.3413193965))),
        srgb_encoded(dot(cone, vec3<f32>(-0.0041960863, -0.7034186147, 1.7076147010))),
    );
}
