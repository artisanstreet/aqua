use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub struct ReferenceShader(pub fn(&[f32], [f32; 2]) -> [f32; 4]);

impl PartialEq for ReferenceShader {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::fn_addr_eq(self.0, other.0)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CompiledShader {
    pub entry: String,
    pub dxbc: Vec<u8>,
    pub spirv: Vec<u8>,
    pub msl: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FragmentShader {
    pub name: Arc<str>,
    pub hlsl: Arc<str>,
    pub entry: Arc<str>,
    pub compiled: Option<CompiledShader>,
    pub reference: Option<ReferenceShader>,
}

impl FragmentShader {
    pub fn precompiled(
        name: impl Into<Arc<str>>,
        compiled: CompiledShader,
        reference: Option<ReferenceShader>,
    ) -> Self {
        let entry: Arc<str> = compiled.entry.as_str().into();
        Self {
            name: name.into(),
            hlsl: "".into(),
            entry,
            compiled: Some(compiled),
            reference,
        }
    }
}
