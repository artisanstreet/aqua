#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Vertex,
    Pixel,
    Compute,
}

#[derive(Clone, Copy, Debug)]
pub struct Blob {
    pub symbol: &'static str,
    pub name: &'static str,
    pub stage: Stage,
    pub bytes: &'static [u8],
}

include!(concat!(env!("OUT_DIR"), "/blobs.rs"));

pub fn find_dxbc(name: &str) -> Option<&'static Blob> {
    DXBC.iter().find(|blob| blob.name == name)
}

pub fn find_spirv(name: &str) -> Option<&'static Blob> {
    SPIRV.iter().find(|blob| blob.name == name)
}

pub fn find_msl(name: &str) -> Option<&'static Blob> {
    MSL.iter().find(|blob| blob.name == name)
}

pub fn find_wgsl(name: &str) -> Option<&'static str> {
    WGSL.iter()
        .find(|(entry, _)| *entry == name)
        .map(|(_, source)| *source)
}

pub fn compiled(entry: &'static str) -> aqua_core::shader::CompiledShader {
    aqua_core::shader::CompiledShader {
        entry: find_msl(entry).map_or(entry, |blob| blob.symbol),
        #[cfg(target_arch = "wasm32")]
        wgsl: find_wgsl(entry).unwrap_or(""),
        #[cfg(not(target_arch = "wasm32"))]
        wgsl: "",
        dxbc: find_dxbc(entry).map_or(&[][..], |blob| blob.bytes),
        spirv: find_spirv(entry).map_or(&[][..], |blob| blob.bytes),
        msl: find_msl(entry).map_or("", |blob| {
            std::str::from_utf8(blob.bytes).expect("invariant: generated MSL is UTF-8")
        }),
    }
}
