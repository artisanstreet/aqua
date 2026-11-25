struct Parameters {
    parameters: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: Parameters;
@group(0) @binding(16) var input0: texture_2d<f32>;
@group(0) @binding(48) var output: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(64, 1, 1)
fn cs_row_box_blur(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = textureDimensions(output);
    if id.x >= dims.x || id.y >= dims.y {
        return;
    }
    let reach = i32(floor(max(params.parameters.x, 0.0) + 0.5));
    var sum = vec4<f32>(0.0);
    let max_x = i32(dims.x) - 1;
    for (var offset = -reach; offset <= reach; offset += 1) {
        let tap = clamp(i32(id.x) + offset, 0, max_x);
        sum += textureLoad(input0, vec2<i32>(tap, i32(id.y)), 0);
    }
    textureStore(output, vec2<i32>(id.xy), sum / f32(2 * reach + 1));
}
