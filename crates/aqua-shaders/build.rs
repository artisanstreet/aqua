use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use aqua_shader_build::{compile_asset, Stage};

struct Entry {
    file: &'static str,
    entry: &'static str,
}

const ENTRIES: &[Entry] = &[
    #[cfg(feature = "bundle-example")]
    Entry {
        file: "bundle.wgsl",
        entry: "bundle_backdrop",
    },
    Entry {
        file: "transition.wgsl",
        entry: "transition",
    },
    Entry {
        file: "quad.wgsl",
        entry: "vs_srgba",
    },
    Entry {
        file: "quad.wgsl",
        entry: "vs_solid",
    },
    Entry {
        file: "quad.wgsl",
        entry: "ps_solid",
    },
    Entry {
        file: "quad.wgsl",
        entry: "vs_quad",
    },
    Entry {
        file: "quad.wgsl",
        entry: "ps_quad",
    },
    Entry {
        file: "layer.wgsl",
        entry: "ps_layer",
    },
    Entry {
        file: "layer.wgsl",
        entry: "vs_fullscreen",
    },
    Entry {
        file: "layer.wgsl",
        entry: "ps_copy",
    },
    Entry {
        file: "shadow.wgsl",
        entry: "vs_shadow",
    },
    Entry {
        file: "shadow.wgsl",
        entry: "ps_shadow",
    },
    Entry {
        file: "blur.wgsl",
        entry: "ps_blur_down",
    },
    Entry {
        file: "blur.wgsl",
        entry: "ps_blur_up",
    },
    Entry {
        file: "glyph.wgsl",
        entry: "vs_glyph",
    },
    Entry {
        file: "glyph.wgsl",
        entry: "ps_glyph",
    },
    Entry {
        file: "glyph.wgsl",
        entry: "ps_glyph_subpixel",
    },
    Entry {
        file: "slug.wgsl",
        entry: "vs_slug",
    },
    Entry {
        file: "slug.wgsl",
        entry: "ps_slug",
    },
    Entry {
        file: "image.wgsl",
        entry: "vs_image",
    },
    Entry {
        file: "image.wgsl",
        entry: "ps_image",
    },
    Entry {
        file: "image.wgsl",
        entry: "ps_image_replace",
    },
    Entry {
        file: "color_matrix.wgsl",
        entry: "ps_color_matrix",
    },
    Entry {
        file: "compute.wgsl",
        entry: "cs_row_box_blur",
    },
    Entry {
        file: "custom.wgsl",
        entry: "vs_custom",
    },
];

fn stage_ident(stage: Stage) -> &'static str {
    match stage {
        Stage::Vertex => "Vertex",
        Stage::Fragment => "Pixel",
        Stage::Compute => "Compute",
    }
}

fn write_table(generated: &mut String, name: &str, rows: &[(String, Stage, PathBuf, String)]) {
    writeln!(generated, "pub static {name}: &[Blob] = &[").unwrap();
    for (entry, stage, path, symbol) in rows {
        writeln!(
            generated,
            "    Blob {{ name: \"{entry}\", symbol: \"{symbol}\", stage: Stage::{}, bytes: include_bytes!(\"{}\") }},",
            stage_ident(*stage),
            path.display().to_string().replace('\\', "/")
        )
        .unwrap();
    }
    generated.push_str("];\n");
}

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let wgsl_dir = manifest.join("wgsl");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=wgsl");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=AQUA_FXC");
    println!("cargo:rerun-if-env-changed=AQUA_SHADERS_SKIP");

    let skip = env::var_os("AQUA_SHADERS_SKIP").is_some_and(|v| v == "1");
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    let mut dxbc_rows = Vec::new();
    let mut spirv_rows = Vec::new();
    let mut msl_rows = Vec::new();

    if skip {
        println!(
            "cargo:warning=AQUA_SHADERS_SKIP=1: shader tables are empty, the GPU backends will fail at runtime"
        );
    } else {
        let rows = match target_os.as_str() {
            "windows" => Some(&mut dxbc_rows),
            "linux" => Some(&mut spirv_rows),
            "macos" => Some(&mut msl_rows),
            _ => None,
        };
        if let Some(rows) = rows {
            for entry in ENTRIES {
                let (stage, blob, symbol) =
                    compile_asset(&wgsl_dir.join(entry.file), entry.entry, &target_os, &out)
                        .unwrap_or_else(|error| panic!("{error}"));
                rows.push((entry.entry.to_owned(), stage, blob, symbol));
            }
        }
    }

    let mut generated = String::new();
    write_table(&mut generated, "DXBC", &dxbc_rows);
    write_table(&mut generated, "SPIRV", &spirv_rows);
    write_table(&mut generated, "MSL", &msl_rows);
    fs::write(out.join("blobs.rs"), generated).unwrap();
}
