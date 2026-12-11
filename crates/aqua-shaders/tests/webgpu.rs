use aqua_shaders::WGSL;
use naga::valid::{Capabilities, ValidationFlags, Validator};

#[test]
fn built_in_wgsl_requires_dual_source_blending_only_for_blend_entry_points() {
    for &(entry, source) in WGSL {
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|error| panic!("{entry}: {}", error.emit_to_string(source)));
        assert!(
            module.entry_points.iter().any(|point| point.name == entry),
            "{entry} is missing from its source"
        );
        let capabilities = match entry {
            "ps_glyph_subpixel" | "ps_image_replace" => Capabilities::DUAL_SOURCE_BLENDING,
            _ => Capabilities::empty(),
        };
        Validator::new(ValidationFlags::all(), capabilities)
            .validate(&module)
            .unwrap_or_else(|error| panic!("{entry}: {}", error.emit_to_string(source)));
    }
}
