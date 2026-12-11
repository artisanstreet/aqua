use crate::{compile_file, BuildError, Stage, Target};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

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

fn tool_path(path: &Path, wsl: bool) -> Result<String, BuildError> {
    if !wsl {
        return Ok(path.display().to_string());
    }
    let output = Command::new("wslpath")
        .arg("-w")
        .arg(path)
        .output()
        .map_err(|source| BuildError::Io {
            path: path.into(),
            source,
        })?;
    if !output.status.success() {
        return Err(BuildError::Compiler {
            entry: path.display().to_string(),
            message: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn assemble_dxbc(
    fxc: &Path,
    wsl: bool,
    hlsl_path: &Path,
    dxbc_path: &Path,
    entry: &str,
    stage: Stage,
) -> Result<(), BuildError> {
    let output = Command::new(fxc)
        .args([
            "/nologo",
            "/O3",
            "/T",
            hlsl_profile(stage),
            "/E",
            entry,
            "/Fo",
            &tool_path(dxbc_path, wsl)?,
            &tool_path(hlsl_path, wsl)?,
        ])
        .output()
        .map_err(|source| BuildError::Io {
            path: fxc.into(),
            source,
        })?;
    if !output.status.success() || !dxbc_path.exists() {
        return Err(BuildError::Compiler {
            entry: entry.into(),
            message: format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
        });
    }
    Ok(())
}

pub fn compile_asset(
    path: &Path,
    entry: &str,
    target_os: &str,
    out: &Path,
) -> Result<(Stage, PathBuf, String), BuildError> {
    let (target, extension) = match target_os {
        "windows" => (Target::HlslSm50, "dxbc"),
        "macos" | "ios" => (Target::Msl, "metal"),
        _ => (Target::Spirv, "spv"),
    };
    let shader = compile_file(path, entry, target)?;
    let dest = out.join(format!("{entry}.{extension}"));
    if target == Target::HlslSm50 {
        let (compiler, wsl) = locate_fxc().ok_or(BuildError::MissingFxc)?;
        let hlsl = out.join(format!("{entry}.hlsl"));
        fs::write(&hlsl, shader.bytes).map_err(|source| BuildError::Io {
            path: hlsl.clone(),
            source,
        })?;
        assemble_dxbc(&compiler, wsl, &hlsl, &dest, entry, shader.stage)?;
    } else {
        fs::write(&dest, shader.bytes).map_err(|source| BuildError::Io {
            path: dest.clone(),
            source,
        })?;
    }
    Ok((shader.stage, dest, shader.native_entry))
}

pub fn compile_dir(directory: impl AsRef<Path>) -> Result<(), BuildError> {
    let directory = directory.as_ref();
    println!("cargo:rerun-if-changed={}", directory.display());
    println!("cargo:rerun-if-env-changed=AQUA_FXC");
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or(BuildError::BuildEnvironment("OUT_DIR"))?);
    let target = env::var("CARGO_CFG_TARGET_OS")
        .map_err(|_| BuildError::BuildEnvironment("CARGO_CFG_TARGET_OS"))?;
    let web = env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32");
    let mut entries = std::collections::BTreeSet::new();
    for file in fs::read_dir(directory).map_err(|source| BuildError::Io {
        path: directory.into(),
        source,
    })? {
        let path = file
            .map_err(|source| BuildError::Io {
                path: directory.into(),
                source,
            })?
            .path();
        if path.extension().is_none_or(|ext| ext != "wgsl") {
            continue;
        }
        let source = fs::read_to_string(&path).map_err(|source| BuildError::Io {
            path: path.clone(),
            source,
        })?;
        let (module, _) = crate::parse_and_validate(&path.display().to_string(), &source)?;
        for ep in module.entry_points {
            if !entries.insert(ep.name.clone()) {
                return Err(BuildError::DuplicateEntry(ep.name));
            }
            let symbol = if web {
                let path = out.join(format!("{}.wgsl", ep.name));
                fs::write(&path, &source).map_err(|source| BuildError::Io { path, source })?;
                ep.name.clone()
            } else {
                let (_, _, symbol) = compile_asset(&path, &ep.name, &target, &out)?;
                symbol
            };
            let path = out.join(format!("{}.entry", ep.name));
            fs::write(&path, symbol).map_err(|source| BuildError::Io { path, source })?;
        }
    }
    Ok(())
}
