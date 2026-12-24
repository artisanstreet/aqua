#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleMask {
    pub width: u32,
    pub height: u32,
    pub alpha: Vec<u8>,
}

pub trait TitleRaster {
    fn raster(&self, title: &str, size_px: f32, max_width_px: u32) -> Option<TitleMask>;
}
