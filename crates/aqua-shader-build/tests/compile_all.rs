use std::path::PathBuf;

use aqua_shader_build::{compile_file, Target};

const ENTRIES: &[(&str, &str)] = &[
    ("quad.wgsl", "vs_srgba"),
    ("quad.wgsl", "vs_solid"),
    ("quad.wgsl", "ps_solid"),
    ("quad.wgsl", "vs_quad"),
    ("quad.wgsl", "ps_quad"),
    ("layer.wgsl", "ps_layer"),
    ("layer.wgsl", "vs_fullscreen"),
    ("layer.wgsl", "ps_copy"),
    ("shadow.wgsl", "vs_shadow"),
    ("shadow.wgsl", "ps_shadow"),
    ("blur.wgsl", "ps_blur_down"),
    ("blur.wgsl", "ps_blur_up"),
    ("glyph.wgsl", "vs_glyph"),
    ("glyph.wgsl", "ps_glyph"),
    ("glyph.wgsl", "ps_glyph_subpixel"),
    ("slug.wgsl", "vs_slug"),
    ("slug.wgsl", "ps_slug"),
    ("image.wgsl", "vs_image"),
    ("image.wgsl", "ps_image"),
    ("image.wgsl", "ps_image_replace"),
    ("color_matrix.wgsl", "ps_color_matrix"),
    ("compute.wgsl", "cs_row_box_blur"),
    ("custom.wgsl", "vs_custom"),
];

#[test]
fn all_builtin_wgsl_shaders_compile_to_spirv_msl_and_hlsl() {
    let wgsl_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../aqua-shaders/wgsl");
    for (file, entry) in ENTRIES {
        let path = wgsl_dir.join(file);
        for target in [Target::Spirv, Target::Msl, Target::HlslSm50] {
            let compiled = compile_file(&path, entry, target)
                .unwrap_or_else(|err| panic!("{file}/{entry} ({target:?}): {err}"));
            assert!(
                !compiled.bytes.is_empty(),
                "{file}/{entry} ({target:?}) produced empty output"
            );
        }
    }
}

#[test]
fn d3d11_samples_from_the_texture_and_sampler_slots_the_device_binds() {
    let wgsl = "
        @group(0) @binding(19) var image: texture_2d<f32>;
        @group(0) @binding(34) var filter_sampler: sampler;
        @fragment fn sample_image(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
            return textureSampleLevel(image, filter_sampler, uv, 0.0);
        }
    ";
    let compiled =
        aqua_shader_build::compile_wgsl("sampler", wgsl, "sample_image", Target::HlslSm50)
            .expect("compile the sampled image for D3D11");
    let source = String::from_utf8(compiled.bytes).expect("HLSL is UTF-8");
    assert!(source.contains("register(t3)"), "{source}");
    assert!(source.contains("register(s2)"), "{source}");
    assert!(!source.contains(", space"), "{source}");
}
