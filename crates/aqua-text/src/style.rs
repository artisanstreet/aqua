use unicode_segmentation::UnicodeSegmentation;
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FontFamily {
    SansSerif,
    Serif,
    Monospace,
    Cursive,
    Fantasy,
    Named(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontWeight(pub u16);

impl FontWeight {
    pub const THIN: FontWeight = FontWeight(100);
    pub const LIGHT: FontWeight = FontWeight(300);
    pub const NORMAL: FontWeight = FontWeight(400);
    pub const MEDIUM: FontWeight = FontWeight(500);
    pub const BOLD: FontWeight = FontWeight(700);
    pub const BLACK: FontWeight = FontWeight(900);
}

impl Default for FontWeight {
    fn default() -> Self {
        FontWeight::NORMAL
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FontSlant {
    #[default]
    Normal,
    Italic,
    Oblique,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FontStretch {
    Condensed,
    #[default]
    Normal,
    Expanded,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct FontFeature {
    pub tag: [u8; 4],
    pub value: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub families: Vec<FontFamily>,
    pub size_px: f32,
    pub line_height_px: f32,
    pub weight: FontWeight,
    pub slant: FontSlant,
    pub stretch: FontStretch,
    pub letter_spacing_em: Option<f32>,
    pub font_features: Vec<FontFeature>,
    pub hsla_color: Option<[f32; 4]>,
    pub hsl_color: Option<[f32; 4]>,
    pub underline: bool,
    pub strikethrough: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            families: vec![FontFamily::SansSerif],
            size_px: 16.0,
            line_height_px: 22.0,
            weight: FontWeight::NORMAL,
            slant: FontSlant::Normal,
            stretch: FontStretch::Normal,
            letter_spacing_em: None,
            font_features: Vec::new(),
            hsla_color: None,
            hsl_color: None,
            underline: false,
            strikethrough: false,
        }
    }
}

impl TextStyle {
    pub(crate) fn shaping_hash(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        self.families.hash(hasher);
        self.size_px.to_bits().hash(hasher);
        self.line_height_px.to_bits().hash(hasher);
        self.weight.hash(hasher);
        self.slant.hash(hasher);
        self.stretch.hash(hasher);
        self.letter_spacing_em.map(f32::to_bits).hash(hasher);
        self.font_features.hash(hasher);
    }

    pub(crate) fn identity_hash(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        self.shaping_hash(hasher);
        self.hsla_color
            .map(|color| color.map(f32::to_bits))
            .hash(hasher);
        self.hsl_color
            .map(|color| color.map(f32::to_bits))
            .hash(hasher);
        self.underline.hash(hasher);
        self.strikethrough.hash(hasher);
    }

    pub fn cache_key(&self) -> String {
        let families: Vec<String> = self
            .families
            .iter()
            .map(|f| match f {
                FontFamily::SansSerif => "sans".to_string(),
                FontFamily::Serif => "serif".to_string(),
                FontFamily::Monospace => "mono".to_string(),
                FontFamily::Cursive => "cursive".to_string(),
                FontFamily::Fantasy => "fantasy".to_string(),
                FontFamily::Named(n) => format!("n:{n}"),
            })
            .collect();
        format!(
            "fam={}|size={:.3}|lh={:.3}|w={}|s={:?}|st={:?}|ls={:?}|features={:?}|color={:?}|source_color={:?}|u={}|strike={}",
            families.join(","),
            self.size_px,
            self.line_height_px,
            self.weight.0,
            self.slant,
            self.stretch,
            self.letter_spacing_em,
            self.font_features,
            self.hsla_color.map(|color| color.map(f32::to_bits)),
            self.hsl_color.map(|color| color.map(f32::to_bits)),
            self.underline,
            self.strikethrough,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SpanBackground {
    Solid([f32; 4]),
    Selection,
}

impl std::hash::Hash for SpanBackground {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match self {
            Self::Solid(hsla) => {
                state.write_u8(0);
                hsla.map(f32::to_bits).hash(state);
            }
            Self::Selection => state.write_u8(1),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StyledSpan {
    inline_cell_width: Option<f32>,
    pub interaction: Option<u64>,
    pub color_srgb: Option<[u8; 4]>,
    pub color_hsla: Option<[f32; 4]>,
    pub source_color_hsla: Option<[f32; 4]>,
    pub gradient: Option<aqua_core::scene::TextGradient>,
    pub background: Option<SpanBackground>,
    pub text: String,
    pub style: TextStyle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineCellError {
    InvalidWidth,
    ExpectedOneGrapheme,
}

impl StyledSpan {
    pub fn inline_cell(mut self, width: f32) -> Result<Self, InlineCellError> {
        if !width.is_finite() || width <= 0.0 {
            return Err(InlineCellError::InvalidWidth);
        }
        if self.text.graphemes(true).count() != 1 || self.text.contains(['\n', '\r']) {
            return Err(InlineCellError::ExpectedOneGrapheme);
        }
        self.inline_cell_width = Some(width);
        Ok(self)
    }
    pub fn inline_cell_width(&self) -> Option<f32> {
        self.inline_cell_width
    }

    pub fn link(mut self, id: u64) -> Self {
        self.interaction = Some(id);
        self
    }

    pub fn color(mut self, rgba_srgb: [u8; 4]) -> Self {
        self.color_hsla = None;
        self.source_color_hsla = None;
        self.color_srgb = Some(rgba_srgb);
        self
    }
    pub fn hsla_color(mut self, hsla: [f32; 4]) -> Self {
        self.color_srgb = None;
        self.source_color_hsla = None;
        self.color_hsla = Some(hsla);
        self
    }
    pub fn hsl_color(mut self, hsla: [f32; 4]) -> Self {
        self.color_srgb = None;
        self.color_hsla = None;
        self.source_color_hsla = Some(hsla);
        self
    }
    pub fn text_gradient(mut self, gradient: aqua_core::scene::TextGradient) -> Self {
        self.gradient = Some(gradient);
        self
    }
    pub fn background_paint(mut self, hsla: [f32; 4]) -> Self {
        self.background = Some(SpanBackground::Solid(hsla));
        self
    }
    pub fn selection_background(mut self) -> Self {
        self.background = Some(SpanBackground::Selection);
        self
    }
    pub fn new(text: impl Into<String>, style: TextStyle) -> Self {
        Self {
            inline_cell_width: None,
            interaction: None,
            color_srgb: None,
            color_hsla: None,
            source_color_hsla: None,
            gradient: None,
            background: None,
            text: text.into(),
            style,
        }
    }

    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            inline_cell_width: None,
            interaction: None,
            color_srgb: None,
            color_hsla: None,
            source_color_hsla: None,
            gradient: None,
            background: None,
            text: text.into(),
            style: TextStyle::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WrapMode {
    None,
    Glyph,
    Word,
    #[default]
    WordOrGlyph,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextAlign {
    #[default]
    Start,
    End,
    Left,
    Right,
    Center,
    Justify,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LineMode {
    #[default]
    Single,
    Multi,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_key_changes_with_style_fields() {
        let a = TextStyle::default();
        let mut b = a.clone();
        b.weight = FontWeight::BOLD;
        assert_ne!(a.cache_key(), b.cache_key());
        let mut c = a.clone();
        c.size_px = 18.0;
        assert_ne!(a.cache_key(), c.cache_key());
    }
}
