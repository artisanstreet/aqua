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
    let wgsl_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../aqua-shaders/wgsl");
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
