use std::fmt;

use aqua_core::NodeId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VectorFeature {
    ClipPath,
    Mask,
    Filter,
    BlendMode,
    Text,
    Image,
    HardEdges,
    Gradient,
}

impl fmt::Display for VectorFeature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ClipPath => "a clip path",
            Self::Mask => "a mask",
            Self::Filter => "a filter",
            Self::BlendMode => "a blend mode",
            Self::Text => "text",
            Self::Image => "an embedded image",
            Self::HardEdges => "edges without smoothing",
            Self::Gradient => "a gradient the GPU path cannot draw",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LayerItem {
    Text,
    ContentBlur,
    BackdropBlur,
    Shader,
    ExternalLayer,
}

impl fmt::Display for LayerItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Text => "text",
            Self::ContentBlur => "a content blur",
            Self::BackdropBlur => "a backdrop blur",
            Self::Shader => "a shader",
            Self::ExternalLayer => "an external layer",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RenderDiagnosticKind {
    VectorRasterized { feature: VectorFeature },
    MovingLayerRedrawn { item: LayerItem },
}

impl fmt::Display for RenderDiagnosticKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::VectorRasterized { feature } => write!(
                f,
                "this element shows a new SVG every frame, and each one uses {feature}, which is \
                 drawn on the CPU. Pass one Svg and scale it, or draw it with Painter shapes."
            ),
            Self::MovingLayerRedrawn { item } => write!(
                f,
                "this element moves, but it contains {item}, so its pixels are drawn again on \
                 every frame instead of being moved. Take {item} out of the moving element."
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RenderDiagnostic {
    pub node: NodeId,
    pub kind: RenderDiagnosticKind,
}
