use std::path::PathBuf;

use aqua_shader_build::{compile_wgsl, Target};

const ENTRIES: &[(&str, &str, Option<&str>)] = &[
    ("quad.wgsl", "vs_srgba", None),
    ("quad.wgsl", "vs_solid", None),
    ("quad.wgsl", "ps_solid", None),
    ("quad.wgsl", "vs_quad", None),
    ("quad.wgsl", "ps_quad", None),
    ("layer.wgsl", "ps_layer", None),
    ("layer.wgsl", "vs_fullscreen", None),
    ("layer.wgsl", "ps_copy", None),
    ("shadow.wgsl", "vs_shadow", None),
    ("shadow.wgsl", "ps_shadow", None),
    ("blur.wgsl", "ps_blur_down", None),
    ("blur.wgsl", "ps_blur_up", None),
    ("glyph.wgsl", "vs_glyph", None),
    ("glyph.wgsl", "ps_glyph", None),
    (
        "glyph.wgsl",
        "ps_glyph_subpixel",
        Some("glyph_subpixel.wgsl"),
    ),
    ("slug.wgsl", "vs_slug", None),
    ("slug.wgsl", "ps_slug", None),
    ("image.wgsl", "vs_image", None),
    ("image.wgsl", "ps_image", None),
    ("image.wgsl", "ps_image_replace", Some("image_replace.wgsl")),
    ("color_matrix.wgsl", "ps_color_matrix", None),
    ("compute.wgsl", "cs_row_box_blur", None),
    ("custom.wgsl", "vs_custom", None),
];

#[test]
fn all_builtin_wgsl_shaders_compile_to_spirv_msl_and_hlsl() {
    let wgsl_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../aqua-shaders/wgsl");
    for (file, entry, blend) in ENTRIES {
        let read = |path: PathBuf| {
            std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()))
        };
        let base = read(wgsl_dir.join(file));
        let source = match blend {
            Some(blend) => format!(
                "enable dual_source_blending;\n{base}\n{}",
                read(wgsl_dir.join("blend").join(blend))
            ),
            None => base,
        };
        for target in [Target::Spirv, Target::Msl, Target::HlslSm50] {
            let compiled = compile_wgsl(file, &source, entry, target)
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
