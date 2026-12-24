use aqua_media::hash::FastMap;

use aqua_core::geometry::Rect;
use aqua_core::{Oklch, Srgba8};
use aqua_graph::{GlyphInstance, ImageInstance};
use aqua_media::atlas::{ColorGlyphBitmap, GlyphBitmap, GlyphKey, GlyphRaster, PageId, Slot};
use aqua_media::residency::{GlyphSlot, Residency, ResidencyError};
use aqua_media::upload::{glyph_instance, image_instance};

use crate::font::{FontId, FontManager, GenerationalCache, SharedFonts};
use crate::layout::LaidOut;
use crate::raster::{
    place_glyph, ForegroundUse, GlyphImage, Palette, RasterKey, Rasterizer, SIZE_STEPS,
};
use crate::style::FontStretch;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct FaceKey {
    font_id: FontId,
    weight: u16,
    stretch: FontStretch,
    synthetic_italic: bool,
    optical: crate::optical::OpticalSize,
    palette: Palette,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RunStyle {
    pub color: Oklch,
    pub opacity: f32,
    pub clip: Option<Rect>,
}

#[derive(Clone, Debug, Default)]
pub struct TextDraw {
    pub masks: Vec<(PageId, GlyphInstance)>,
    pub colors: Vec<(PageId, ImageInstance)>,
    pub blank: usize,
}

pub struct GlyphResolver {
    interned: FastMap<FaceKey, u32>,
    foreground_uses: GenerationalCache<(FontId, u16), ForegroundUse>,
    rasterizer: Rasterizer,
}

impl Default for GlyphResolver {
    fn default() -> Self {
        Self::new()
    }
}

fn into_raster(image: GlyphImage) -> GlyphRaster {
    match image {
        GlyphImage::Mask(bitmap) => GlyphRaster::Mask(GlyphBitmap {
            width: bitmap.width,
            height: bitmap.height,
            left: bitmap.left,
            top: bitmap.top,
            coverage: bitmap.data,
        }),
        GlyphImage::SubpixelRgb(bitmap) => {
            let mut rgba = Vec::with_capacity(bitmap.width as usize * bitmap.height as usize * 4);
            for rgb in bitmap.data.as_chunks::<3>().0 {
                let alpha = rgb[0].max(rgb[1]).max(rgb[2]);
                rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], alpha]);
            }
            GlyphRaster::Subpixel(ColorGlyphBitmap {
                width: bitmap.width,
                height: bitmap.height,
                left: bitmap.left,
                top: bitmap.top,
                premultiplied_rgba: rgba,
            })
        }
        GlyphImage::Color(bitmap) => GlyphRaster::Color(ColorGlyphBitmap {
            width: bitmap.width,
            height: bitmap.height,
            left: bitmap.left,
            top: bitmap.top,
            premultiplied_rgba: bitmap.data,
        }),
    }
}

impl GlyphResolver {
    #[cfg(windows)]
    pub fn refresh_window(&mut self, hwnd: isize) -> bool {
        self.rasterizer.refresh_window(hwnd)
    }
    pub fn new() -> Self {
        Self {
            interned: FastMap::default(),
            foreground_uses: GenerationalCache::new(8192),
            rasterizer: Rasterizer::new(),
        }
    }

    pub fn native() -> Self {
        Self {
            rasterizer: Rasterizer::native(),
            ..Self::new()
        }
    }

    #[cfg(target_os = "linux")]
    pub fn take_native_error(&mut self) -> Option<crate::raster::NativeRasterError> {
        self.rasterizer.take_native_error()
    }

    pub fn blend(&self) -> Option<crate::raster::TextBlend> {
        self.rasterizer.blend()
    }

    pub fn ink(&self, luminance: f32) -> crate::raster::Ink {
        self.rasterizer.ink(luminance)
    }

    pub fn follow_desktop(&mut self, desktop: aqua_protocol::prefs::DesktopText) -> bool {
        self.rasterizer.follow_desktop(desktop)
    }

    pub fn key(&mut self, key: &RasterKey) -> GlyphKey {
        let face = FaceKey {
            font_id: key.font_id,
            weight: key.weight,
            stretch: key.stretch,
            synthetic_italic: key.synthetic_italic,
            optical: key.optical,
            palette: key.palette,
        };
        let next = u32::try_from(self.interned.len()).expect("invariant: face ids fit in 32 bits");
        let id = *self.interned.entry(face).or_insert(next);
        let foreground = u32::from_le_bytes(key.foreground.0);
        GlyphKey {
            font: u64::from(id) | (u64::from(foreground) << 32),
            glyph: u32::from(key.glyph_id),
            size_sixty_fourths: (key.size_px() * SIZE_STEPS).round() as u32,
            subpixel: key.subpixel,
            variant: key.ink.variant(),
        }
    }

    pub fn resolve(
        &mut self,
        residency: &mut Residency,
        fonts: &mut FontManager,
        key: &RasterKey,
    ) -> Result<GlyphSlot, ResidencyError> {
        let key = self.settle_foreground(key, || key.foreground, || fonts.foreground_use(key));
        self.resolve_with(residency, &key, |rasterizer, raster| {
            rasterizer.rasterize(fonts, raster)
        })
    }

    pub fn resolve_shared(
        &mut self,
        residency: &mut Residency,
        fonts: &SharedFonts,
        key: &RasterKey,
    ) -> Result<GlyphSlot, ResidencyError> {
        self.resolve_shared_with(residency, fonts, key, || key.foreground)
    }

    pub fn resolve_shared_with(
        &mut self,
        residency: &mut Residency,
        fonts: &SharedFonts,
        key: &RasterKey,
        foreground: impl FnOnce() -> Srgba8,
    ) -> Result<GlyphSlot, ResidencyError> {
        let key = self.settle_foreground(key, foreground, || fonts.lock().foreground_use(key));
        self.resolve_with(residency, &key, |rasterizer, raster| {
            rasterizer.rasterize(&mut fonts.lock(), raster)
        })
    }

    fn settle_foreground(
        &mut self,
        key: &RasterKey,
        foreground: impl FnOnce() -> Srgba8,
        survey: impl FnOnce() -> ForegroundUse,
    ) -> RasterKey {
        let glyph = (key.font_id, key.glyph_id);
        let used = self
            .foreground_uses
            .get(&glyph)
            .copied()
            .unwrap_or_else(|| {
                let used = survey();
                self.foreground_uses.insert(glyph, used);
                used
            });
        RasterKey {
            foreground: used.settle(foreground),
            ..*key
        }
    }

    fn resolve_with(
        &mut self,
        residency: &mut Residency,
        key: &RasterKey,
        mut rasterize: impl FnMut(&mut Rasterizer, &RasterKey) -> Option<GlyphImage>,
    ) -> Result<GlyphSlot, ResidencyError> {
        let glyph = self.key(key);
        let mut source = |requested: &GlyphKey| {
            let raster = RasterKey {
                size_bits: (requested.size_sixty_fourths as f32 / SIZE_STEPS).to_bits(),
                subpixel: requested.subpixel,
                ..*key
            };
            rasterize(&mut self.rasterizer, &raster)
                .filter(|image| !image.bitmap().is_empty())
                .map(into_raster)
        };
        residency.glyph_any(glyph, &mut source)
    }

    pub fn lower(
        &mut self,
        residency: &mut Residency,
        fonts: &mut FontManager,
        laid: &LaidOut,
        origin: [f32; 2],
        style: RunStyle,
    ) -> Result<TextDraw, ResidencyError> {
        let foreground = Srgba8(style.color.to_srgb8());
        let mut draw = TextDraw::default();
        for line in &laid.lines {
            for glyph in &line.glyphs {
                let mut placement =
                    place_glyph(glyph, origin[0], origin[1] + line.baseline_y, true);
                placement.key.foreground = foreground;
                let pen = [placement.x, placement.y];
                match self.resolve(residency, fonts, &placement.key)? {
                    GlyphSlot::Mask(Slot::Resident(resident))
                    | GlyphSlot::Subpixel(Slot::Resident(resident)) => draw.masks.push((
                        resident.page,
                        glyph_instance(&resident, pen, style.color, style.clip, style.opacity),
                    )),
                    GlyphSlot::Color(Slot::Resident(resident)) => {
                        let bounds = Rect {
                            x: (placement.color_x() + resident.bearing[0]) as f32,
                            y: (pen[1] - resident.bearing[1]) as f32,
                            w: resident.width as f32,
                            h: resident.height as f32,
                        };
                        draw.colors.push((
                            resident.page,
                            image_instance(&resident, bounds, 0.0, style.opacity, style.clip),
                        ));
                    }
                    GlyphSlot::Subpixel(Slot::Blank { .. })
                    | GlyphSlot::Mask(Slot::Blank { .. })
                    | GlyphSlot::Color(Slot::Blank { .. }) => {
                        draw.blank += 1;
                    }
                }
            }
        }
        Ok(draw)
    }
}
