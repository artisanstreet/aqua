use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aqua_shader_build::{compile_asset, Stage};

struct Entry {
    file: &'static str,
    entry: &'static str,
    blend: Option<&'static str>,
}

const ENTRIES: &[Entry] = &[
    #[cfg(feature = "bundle-example")]
    Entry {
        file: "bundle.wgsl",
        entry: "bundle_backdrop",
        blend: None,
    },
    Entry {
        file: "transition.wgsl",
        entry: "transition",
        blend: None,
    },
    Entry {
        file: "quad.wgsl",
        entry: "vs_srgba",
        blend: None,
    },
    Entry {
        file: "quad.wgsl",
        entry: "vs_solid",
        blend: None,
    },
    Entry {
        file: "quad.wgsl",
        entry: "ps_solid",
        blend: None,
    },
    Entry {
        file: "quad.wgsl",
        entry: "vs_quad",
        blend: None,
    },
    Entry {
        file: "quad.wgsl",
        entry: "ps_quad",
        blend: None,
    },
    Entry {
        file: "layer.wgsl",
        entry: "ps_layer",
        blend: None,
    },
    Entry {
        file: "layer.wgsl",
        entry: "vs_fullscreen",
        blend: None,
    },
    Entry {
        file: "layer.wgsl",
        entry: "ps_copy",
        blend: None,
    },
    Entry {
        file: "shadow.wgsl",
        entry: "vs_shadow",
        blend: None,
    },
    Entry {
        file: "shadow.wgsl",
        entry: "ps_shadow",
        blend: None,
    },
    Entry {
        file: "blur.wgsl",
        entry: "ps_blur_down",
        blend: None,
    },
    Entry {
        file: "blur.wgsl",
        entry: "ps_blur_up",
        blend: None,
    },
    Entry {
        file: "glyph.wgsl",
        entry: "vs_glyph",
        blend: None,
    },
    Entry {
        file: "glyph.wgsl",
        entry: "ps_glyph",
        blend: None,
    },
    Entry {
        file: "glyph.wgsl",
        entry: "ps_glyph_subpixel",
        blend: Some("glyph_subpixel.wgsl"),
    },
    Entry {
        file: "slug.wgsl",
        entry: "vs_slug",
        blend: None,
    },
    Entry {
        file: "slug.wgsl",
        entry: "ps_slug",
        blend: None,
    },
    Entry {
        file: "image.wgsl",
        entry: "vs_image",
        blend: None,
    },
    Entry {
        file: "image.wgsl",
        entry: "ps_image",
        blend: None,
    },
    Entry {
        file: "image.wgsl",
        entry: "ps_image_replace",
        blend: Some("image_replace.wgsl"),
    },
    Entry {
        file: "color_matrix.wgsl",
        entry: "ps_color_matrix",
        blend: None,
    },
    Entry {
        file: "compute.wgsl",
        entry: "cs_row_box_blur",
        blend: None,
    },
    Entry {
        file: "custom.wgsl",
        entry: "vs_custom",
        blend: None,
    },
];

fn stage_ident(stage: Stage) -> &'static str {
    match stage {
        Stage::Vertex => "Vertex",
        Stage::Fragment => "Pixel",
        Stage::Compute => "Compute",
    }
}

struct MetalSdk {
    name: &'static str,
    standard: &'static str,
}

fn metal_sdk(target_os: &str, target_abi: &str) -> Option<MetalSdk> {
    match (target_os, target_abi) {
        ("macos", _) => Some(MetalSdk {
            name: "macosx",
            standard: "-std=macos-metal2.4",
        }),
        ("ios", "sim") => Some(MetalSdk {
            name: "iphonesimulator",
            standard: "-std=ios-metal2.4",
        }),
        ("ios", _) => Some(MetalSdk {
            name: "iphoneos",
            standard: "-std=ios-metal2.4",
        }),
        _ => None,
    }
}

fn compile_metallib(
    out: &Path,
    sdk: &MetalSdk,
    msl_rows: &[(String, Stage, PathBuf, String)],
) -> Option<PathBuf> {
    if msl_rows.is_empty() {
        return None;
    }
    let has_metal = Command::new("xcrun")
        .args(["-sdk", sdk.name, "--find", "metal"])
        .output()
        .is_ok_and(|out| out.status.success());
    if !has_metal {
        return None;
    }
    let mut airs = Vec::with_capacity(msl_rows.len());
    for (entry, _, path, _) in msl_rows {
        let air = out.join(format!("{entry}.air"));
        let status = Command::new("xcrun")
            .args([
                "-sdk",
                sdk.name,
                "metal",
                sdk.standard,
                "-fno-fast-math",
                "-O2",
                "-c",
            ])
            .arg(path)
            .arg("-o")
            .arg(&air)
            .status()
            .ok()?;
        if !status.success() {
            return None;
        }
        airs.push(air);
    }
    let lib = out.join("aqua.metallib");
    let mut cmd = Command::new("xcrun");
    cmd.args(["-sdk", sdk.name, "metallib"]);
    for air in &airs {
        cmd.arg(air);
    }
    let status = cmd.arg("-o").arg(&lib).status().ok()?;
    status.success().then_some(lib)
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

fn write_metallib_table(
    generated: &mut String,
    rows: &[(String, Stage, PathBuf, String)],
    lib: Option<&Path>,
) {
    match lib {
        Some(lib_path) => {
            writeln!(
                generated,
                "pub static METALLIB: &[u8] = include_bytes!(\"{}\");",
                lib_path.display().to_string().replace('\\', "/")
            )
            .unwrap();
            writeln!(generated, "pub static MSL: &[Blob] = &[").unwrap();
            for (entry, stage, path, symbol) in rows {
                let keep_source = matches!(entry.as_str(), "transition" | "bundle_backdrop");
                if keep_source {
                    writeln!(
                        generated,
                        "    Blob {{ name: \"{entry}\", symbol: \"{symbol}\", stage: Stage::{}, bytes: include_bytes!(\"{}\") }},",
                        stage_ident(*stage),
                        path.display().to_string().replace('\\', "/")
                    )
                    .unwrap();
                } else {
                    writeln!(
                        generated,
                        "    Blob {{ name: \"{entry}\", symbol: \"{symbol}\", stage: Stage::{}, bytes: &[] }},",
                        stage_ident(*stage),
                    )
                    .unwrap();
                }
            }
            generated.push_str("];\n");
        }
        None => {
            generated.push_str("pub static METALLIB: &[u8] = &[];\n");
            write_table(generated, "MSL", rows);
        }
    }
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
        println!("cargo:warning=AQUA_SHADERS_SKIP=1: native shader tables are empty");
    }
    let native = match (skip, target_os.as_str()) {
        (false, "windows") => Some(&mut dxbc_rows),
        (false, "linux") => Some(&mut spirv_rows),
        (false, "macos" | "ios") => Some(&mut msl_rows),
        _ => None,
    };
    let mut native = native;
    let mut generated = String::from("pub static WGSL: &[(&str, &str)] = &[\n");
    for entry in ENTRIES {
        let path = match entry.blend {
            Some(blend) => {
                let base = fs::read_to_string(wgsl_dir.join(entry.file))
                    .expect("invariant: built-in base WGSL shader can be read");
                let extension = fs::read_to_string(wgsl_dir.join("blend").join(blend))
                    .expect("invariant: built-in blend WGSL shader can be read");
                let path = out.join(blend);
                fs::write(
                    &path,
                    format!("enable dual_source_blending;\n{base}\n{extension}"),
                )
                .expect("invariant: generated blend WGSL shader can be written");
                path
            }
            None => wgsl_dir.join(entry.file),
        };
        writeln!(
            generated,
            "    ({:?}, include_str!({:?})),",
            entry.entry,
            path.to_string_lossy(),
        )
        .expect("invariant: writing generated shader source table to a string");
        if let Some(rows) = native.as_deref_mut() {
            let (stage, blob, symbol) = compile_asset(&path, entry.entry, &target_os, &out)
                .unwrap_or_else(|error| panic!("{error}"));
            rows.push((entry.entry.to_owned(), stage, blob, symbol));
        }
    }
    generated.push_str("];\n");
    write_table(&mut generated, "DXBC", &dxbc_rows);
    write_table(&mut generated, "SPIRV", &spirv_rows);
    let target_abi = env::var("CARGO_CFG_TARGET_ABI").unwrap_or_default();
    let metallib =
        metal_sdk(&target_os, &target_abi).and_then(|sdk| compile_metallib(&out, &sdk, &msl_rows));
    write_metallib_table(&mut generated, &msl_rows, metallib.as_deref());
    fs::write(out.join("blobs.rs"), generated).unwrap();
}
