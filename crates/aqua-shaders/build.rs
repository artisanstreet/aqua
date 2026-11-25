use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aqua_shader_build::{compile_file, Stage, Target};

struct Entry {
    file: &'static str,
    entry: &'static str,
}

const ENTRIES: &[Entry] = &[
    Entry { file: "quad.wgsl", entry: "vs_srgba" },
    Entry { file: "quad.wgsl", entry: "vs_solid" },
    Entry { file: "quad.wgsl", entry: "ps_solid" },
    Entry { file: "quad.wgsl", entry: "vs_quad" },
    Entry { file: "quad.wgsl", entry: "ps_quad" },
    Entry { file: "layer.wgsl", entry: "ps_layer" },
    Entry { file: "layer.wgsl", entry: "vs_fullscreen" },
    Entry { file: "layer.wgsl", entry: "ps_copy" },
    Entry { file: "shadow.wgsl", entry: "vs_shadow" },
    Entry { file: "shadow.wgsl", entry: "ps_shadow" },
    Entry { file: "blur.wgsl", entry: "ps_blur_down" },
    Entry { file: "blur.wgsl", entry: "ps_blur_up" },
    Entry { file: "glyph.wgsl", entry: "vs_glyph" },
    Entry { file: "glyph.wgsl", entry: "ps_glyph" },
    Entry { file: "glyph.wgsl", entry: "ps_glyph_subpixel" },
    Entry { file: "slug.wgsl", entry: "vs_slug" },
    Entry { file: "slug.wgsl", entry: "ps_slug" },
    Entry { file: "image.wgsl", entry: "vs_image" },
    Entry { file: "image.wgsl", entry: "ps_image" },
    Entry { file: "image.wgsl", entry: "ps_image_replace" },
    Entry { file: "color_matrix.wgsl", entry: "ps_color_matrix" },
    Entry { file: "compute.wgsl", entry: "cs_row_box_blur" },
    Entry { file: "custom.wgsl", entry: "vs_custom" },
];

fn stage_ident(stage: Stage) -> &'static str {
    match stage {
        Stage::Vertex => "Vertex",
        Stage::Fragment => "Pixel",
        Stage::Compute => "Compute",
    }
}

fn hlsl_profile(stage: Stage) -> &'static str {
    match stage {
        Stage::Vertex => "vs_5_0",
        Stage::Fragment => "ps_5_0",
        Stage::Compute => "cs_5_0",
    }
}

fn locate_fxc() -> Option<(PathBuf, bool)> {
    let native_windows = cfg!(windows);
    let explicit = env::var_os("AQUA_FXC").map(PathBuf::from);
    let on_path = |name: &str| {
        env::var_os("PATH").and_then(|paths| {
            env::split_paths(&paths)
                .map(|dir| dir.join(name))
                .find(|candidate| candidate.exists())
        })
    };
    let kits = [
        "/mnt/c/Program Files (x86)/Windows Kits/10/bin",
        "C:\\Program Files (x86)\\Windows Kits\\10\\bin",
    ];
    let from_kit = kits.iter().find_map(|root| {
        let mut versions: Vec<PathBuf> = fs::read_dir(root)
            .ok()?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .collect();
        versions.sort();
        versions
            .into_iter()
            .rev()
            .map(|dir| dir.join("x64").join("fxc.exe"))
            .find(|p| p.exists())
    });
    explicit
        .into_iter()
        .chain(on_path("fxc.exe"))
        .chain(on_path("fxc"))
        .chain(from_kit)
        .find(|p| p.exists())
        .map(|p| {
            let wsl = !native_windows && p.extension().is_some_and(|ext| ext == "exe");
            (p, wsl)
        })
}

fn tool_path(path: &Path, wsl: bool) -> String {
    if !wsl {
        return path.display().to_string();
    }
    let output = Command::new("wslpath")
        .arg("-w")
        .arg(path)
        .output()
        .expect("wslpath required to invoke fxc.exe from WSL");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn assemble_dxbc(
    fxc: &Path,
    wsl: bool,
    hlsl_path: &Path,
    dxbc_path: &Path,
    entry: &str,
    stage: Stage,
) {
    let output = Command::new(fxc)
        .args([
            "/nologo",
            "/O3",
            "/T",
            hlsl_profile(stage),
            "/E",
            entry,
            "/Fo",
            &tool_path(dxbc_path, wsl),
            &tool_path(hlsl_path, wsl),
        ])
        .output()
        .unwrap_or_else(|e| panic!("failed to launch fxc {}: {e}", fxc.display()));
    if !output.status.success() || !dxbc_path.exists() {
        panic!(
            "fxc failed for {entry}:\n{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn write_table(generated: &mut String, name: &str, rows: &[(String, Stage, PathBuf)]) {
    writeln!(generated, "pub static {name}: &[Blob] = &[").unwrap();
    for (entry, stage, path) in rows {
        writeln!(
            generated,
            "    Blob {{ name: \"{entry}\", stage: Stage::{}, bytes: include_bytes!(\"{}\") }},",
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
        match target_os.as_str() {
            "windows" => {
                let (fxc, wsl) = locate_fxc()
                    .expect("fxc not found: set AQUA_FXC to fxc.exe from the Windows SDK");
                for e in ENTRIES {
                    let compiled =
                        compile_file(&wgsl_dir.join(e.file), e.entry, Target::HlslSm50)
                            .unwrap_or_else(|err| panic!("{err}"));
                    let hlsl_path = out.join(format!("{}.hlsl", e.entry));
                    let dxbc_path = out.join(format!("{}.dxbc", e.entry));
                    fs::write(&hlsl_path, &compiled.bytes).unwrap();
                    assemble_dxbc(&fxc, wsl, &hlsl_path, &dxbc_path, e.entry, compiled.stage);
                    dxbc_rows.push((e.entry.to_owned(), compiled.stage, dxbc_path));
                }
            }
            "linux" => {
                for e in ENTRIES {
                    let compiled = compile_file(&wgsl_dir.join(e.file), e.entry, Target::Spirv)
                        .unwrap_or_else(|err| panic!("{err}"));
                    let spv_path = out.join(format!("{}.spv", e.entry));
                    fs::write(&spv_path, &compiled.bytes).unwrap();
                    spirv_rows.push((e.entry.to_owned(), compiled.stage, spv_path));
                }
            }
            "macos" => {
                for e in ENTRIES {
                    let compiled = compile_file(&wgsl_dir.join(e.file), e.entry, Target::Msl)
                        .unwrap_or_else(|err| panic!("{err}"));
                    let msl_path = out.join(format!("{}.metal", e.entry));
                    fs::write(&msl_path, &compiled.bytes).unwrap();
                    msl_rows.push((e.entry.to_owned(), compiled.stage, msl_path));
                }
            }
            _ => {}
        }
    }

    let mut generated = String::new();
    write_table(&mut generated, "DXBC", &dxbc_rows);
    write_table(&mut generated, "SPIRV", &spirv_rows);
    write_table(&mut generated, "MSL", &msl_rows);
    fs::write(out.join("blobs.rs"), generated).unwrap();
}
