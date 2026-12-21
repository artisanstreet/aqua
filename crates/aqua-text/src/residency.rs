use aqua_media::hash::FastMap;

use aqua_core::geometry::Rect;
use aqua_core::Oklch;
use aqua_graph::{GlyphInstance, ImageInstance};
use aqua_media::atlas::{ColorGlyphBitmap, GlyphBitmap, GlyphKey, GlyphRaster, PageId, Slot};
use aqua_media::residency::{GlyphSlot, Residency, ResidencyError};
use aqua_media::upload::{glyph_instance, image_instance};

use crate::font::{FontId, FontManager, SharedFonts};
use crate::layout::LaidOut;
use crate::raster::{place_glyph, quantize_size, GlyphImage, RasterKey, Rasterizer, SIZE_STEPS};
use crate::style::FontStretch;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct FaceKey {
    font_id: FontId,
    weight: u16,
    stretch: FontStretch,
    synthetic_italic: bool,
    optical: crate::optical::OpticalSize,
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

#[derive(Default)]
pub struct GlyphResolver {
    interned: FastMap<FaceKey, u64>,
    faces: Vec<FaceKey>,
    rasterizer: Rasterizer,
}

fn raster_of(faces: &[FaceKey], key: &GlyphKey) -> Option<RasterKey> {
    let face = faces.get(usize::try_from(key.font).ok()?)?;
    Some(RasterKey {
        font_id: face.font_id,
        weight: face.weight,
        stretch: face.stretch,
        synthetic_italic: face.synthetic_italic,
        optical: face.optical,
        glyph_id: u16::try_from(key.glyph).ok()?,
        size_bits: quantize_size(key.size_sixty_fourths as f32 / SIZE_STEPS).to_bits(),
        subpixel: key.subpixel,
        ink: crate::raster::Ink::from_variant(key.variant),
    })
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
        Self::default()
    }

    pub fn native() -> Self {
        Self {
            interned: FastMap::default(),
            faces: Vec::new(),
            rasterizer: Rasterizer::native(),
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
        };
        let faces = &mut self.faces;
        let font = *self.interned.entry(face).or_insert_with(|| {
            faces.push(face);
            faces.len() as u64 - 1
        });
        GlyphKey {
            font,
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
        self.resolve_with(residency, key, |rasterizer, raster| {
            rasterizer.rasterize(fonts, raster)
        })
    }

    pub fn resolve_shared(
        &mut self,
        residency: &mut Residency,
        fonts: &SharedFonts,
        key: &RasterKey,
    ) -> Result<GlyphSlot, ResidencyError> {
        self.resolve_with(residency, key, |rasterizer, raster| {
            rasterizer.rasterize(&mut fonts.lock(), raster)
        })
    }

    fn resolve_with(
        &mut self,
        residency: &mut Residency,
        key: &RasterKey,
        mut rasterize: impl FnMut(&mut Rasterizer, &RasterKey) -> Option<GlyphImage>,
    ) -> Result<GlyphSlot, ResidencyError> {
        let glyph = self.key(key);
        let faces = &self.faces;
        let rasterizer = &mut self.rasterizer;
        let mut source = |requested: &GlyphKey| {
            raster_of(faces, requested)
                .and_then(|raster| rasterize(rasterizer, &raster))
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
        let mut draw = TextDraw::default();
        for line in &laid.lines {
            for glyph in &line.glyphs {
                let placement = place_glyph(glyph, origin[0], origin[1] + line.baseline_y, true);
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
