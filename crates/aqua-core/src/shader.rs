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
    pub entry: &'static str,
    pub dxbc: &'static [u8],
    pub spirv: &'static [u8],
    pub msl: &'static str,
    pub wgsl: &'static str,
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
        let entry: Arc<str> = compiled.entry.into();
        Self {
            name: name.into(),
            hlsl: "".into(),
            entry,
            compiled: Some(compiled),
            reference,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CustomPass {
    program: Arc<FragmentShader>,
    parameters: Arc<[f32]>,
    animated: bool,
}

impl CustomPass {
    pub fn new(shader: CompiledShader) -> Self {
        Self {
            program: Arc::new(FragmentShader::precompiled(shader.entry, shader, None)),
            parameters: Arc::default(),
            animated: false,
        }
    }

    pub fn parameters(mut self, values: impl Into<Arc<[f32]>>) -> Self {
        self.parameters = values.into();
        self
    }

    pub fn animated(mut self, enabled: bool) -> Self {
        self.animated = enabled;
        self
    }

    pub fn draw(&self, bounds: crate::Rect) -> crate::DisplayItem {
        crate::DisplayItem::Shader {
            bounds,
            program: self.program.clone(),
            parameters: self.parameters.clone(),
            animated: self.animated,
        }
    }
}
