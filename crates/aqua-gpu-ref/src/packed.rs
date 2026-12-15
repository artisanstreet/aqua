use aqua_core::{Oklch, Rect};
use aqua_graph::tone::premultiplied_luminance;
use aqua_graph::{
    validate, Coverage, FramePlan, GlyphInstance, LoadOp, PassKind, QuadInstance, ShaderId,
    SolidColor, SolidInstance, TextureFormat, TextureRef, ToneCurve,
};
use aqua_protocol::GpuError;

use crate::raster::{paint_quad, Canvas, Pixel};
use crate::sprites::{draw_mask_glyphs, RefTexture, Textures};

#[derive(Default)]
pub struct BgraFrame {
    width: usize,
    height: usize,
    pixels: Vec<[u8; 4]>,
    masks: Vec<Mask>,
    palette: [Option<(Oklch, [u8; 4])>; 32],
}

struct Mask {
    color: Oklch,
    tone: ToneCurve,
    samples: [[u8; 4]; 256],
}

impl Mask {
    fn new(color: Oklch, tone: ToneCurve) -> Self {
        let pixel = color.to_gpu();
        let luminance = premultiplied_luminance(pixel);
        let samples = std::array::from_fn(|index| {
            let alpha = tone.alpha(index as f32 / 255.0, luminance);
            pack(pixel.map(|channel| channel * alpha))
        });
        Self {
            color,
            tone,
            samples,
        }
    }

    fn blend(&self, row: &mut [[u8; 4]], coverage: &[u8]) {
        for (target, &value) in row.iter_mut().zip(coverage) {
            if value == 0 {
                continue;
            }
            blend(target, self.samples[usize::from(value)]);
        }
    }
}

fn blend(target: &mut [u8; 4], source: [u8; 4]) {
    let inverse = 255 - u16::from(source[3]);
    for (dst, src) in target.iter_mut().zip(source) {
        let background = (u16::from(*dst) * inverse + 127) / 255;
        *dst = src.saturating_add(background as u8);
    }
}

fn pack(pixel: Pixel) -> [u8; 4] {
    let [r, g, b, a] = pixel.map(|value| (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
    [b, g, r, a]
}

impl Canvas for BgraFrame {
    fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    fn read(&self, index: usize) -> Pixel {
        let [b, g, r, a] = self.pixels[index];
        [r, g, b, a].map(|value| f32::from(value) / 255.0)
    }

    fn write(&mut self, index: usize, pixel: Pixel) {
        self.pixels[index] = pack(pixel);
    }

    fn composite(&mut self, index: usize, source: Pixel) {
        blend(&mut self.pixels[index], pack(source));
    }
}

fn aligned(rect: Rect) -> bool {
    [rect.x, rect.y, rect.w, rect.h]
        .into_iter()
        .all(|edge| edge == edge as i32 as f32)
}

fn opaque_rect(quad: &QuadInstance) -> Option<Rect> {
    (quad.radius == 0.0
        && quad.border_width == 0.0
        && quad.opacity == 1.0
        && quad.fill.alpha == 1.0
        && quad.gradient.is_none()
        && quad.linear.is_identity()
        && aligned(quad.bounds)
        && quad.clip.is_none_or(aligned))
    .then(|| {
        quad.clip
            .map_or(quad.bounds, |clip| quad.bounds.intersect(clip))
    })
}

fn covers_surface(kind: &PassKind, surface: Rect) -> bool {
    match kind {
        PassKind::SrgbaSolids { bounds, fills } => {
            bounds.first() == Some(&surface) && fills.first().is_some_and(|fill| fill.0[3] == 255)
        }
        PassKind::Solids { instances } => instances.first().is_some_and(|solid| {
            solid.bounds == surface
                && match solid.fill {
                    SolidColor::Oklch(color) => color.alpha == 1.0,
                    SolidColor::Srgba(color) => color.0[3] == 255,
                }
        }),
        PassKind::Instanced {
            shader: ShaderId::Quad,
            instances,
        } => instances.first().and_then(opaque_rect) == Some(surface),
        _ => false,
    }
}

impl BgraFrame {
    pub fn bytes(&self) -> &[u8] {
        self.pixels.as_flattened()
    }

    fn fill(&mut self, bounds: Rect, color: [u8; 4]) {
        let x0 = (bounds.x as usize).min(self.width);
        let x1 = (bounds.right() as usize).min(self.width);
        let y0 = (bounds.y as usize).min(self.height);
        let y1 = (bounds.bottom() as usize).min(self.height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let rows = &mut self.pixels[y0 * self.width..y1 * self.width];
        if x0 == 0 && x1 == self.width {
            rows.fill(color);
            return;
        }
        for row in rows.chunks_exact_mut(self.width) {
            row[x0..x1].fill(color);
        }
    }

    fn fill_opaque(&mut self, bounds: Rect, fill: Oklch) {
        let key =
            fill.l.to_bits() ^ fill.c.to_bits().rotate_left(11) ^ fill.h.to_bits().rotate_left(19);
        let slot = &mut self.palette[key as usize % self.palette.len()];
        let color = match slot {
            Some((previous, pixel)) if *previous == fill => *pixel,
            _ => {
                let pixel = pack(fill.to_gpu());
                *slot = Some((fill, pixel));
                pixel
            }
        };
        self.fill(bounds, color);
    }

    fn solid(&mut self, solid: SolidInstance) {
        if aligned(solid.bounds) {
            match solid.fill {
                SolidColor::Srgba(color) if color.0[3] == 255 => {
                    let [r, g, b, a] = color.0;
                    return self.fill(solid.bounds, [b, g, r, a]);
                }
                SolidColor::Oklch(color) if color.alpha == 1.0 => {
                    return self.fill_opaque(solid.bounds, color);
                }
                _ => {}
            }
        }
        paint_quad(self, &solid.quad());
    }

    fn quad(&mut self, quad: &QuadInstance) {
        if let Some(clipped) = opaque_rect(quad) {
            self.fill_opaque(clipped, quad.fill);
        } else {
            paint_quad(self, quad);
        }
    }

    fn mask(&mut self, atlas: &RefTexture, glyph: &GlyphInstance, tone: ToneCurve) -> bool {
        if glyph.opacity != 1.0
            || !aligned(glyph.bounds)
            || !aligned(glyph.texels)
            || glyph.bounds.size() != glyph.texels.size()
            || !glyph.clip.is_none_or(aligned)
        {
            return false;
        }
        let mut rect = glyph.bounds.intersect(Rect::from_edges(
            0.0,
            0.0,
            self.width as f32,
            self.height as f32,
        ));
        if let Some(clip) = glyph.clip {
            rect = rect.intersect(clip);
        }
        if rect.is_empty() {
            return true;
        }
        let x = rect.x as usize;
        let y = rect.y as usize;
        let left = (glyph.texels.x + (rect.x - glyph.bounds.x)) as usize;
        let top = (glyph.texels.y + (rect.y - glyph.bounds.y)) as usize;
        let stride = atlas.extent.width as usize;
        let width = rect.w as usize;
        let height = rect.h as usize;
        if left + width > stride || top + height > atlas.extent.height as usize {
            return false;
        }
        let mask = match self
            .masks
            .iter()
            .find(|mask| mask.color == glyph.color && mask.tone == tone)
        {
            Some(mask) => mask,
            None => {
                if self.masks.len() >= 16 {
                    self.masks.clear();
                }
                self.masks.push_mut(Mask::new(glyph.color, tone))
            }
        };
        for dy in 0..height {
            let from = (top + dy) * stride + left;
            let to = (y + dy) * self.width + x;
            mask.blend(
                &mut self.pixels[to..to + width],
                &atlas.data[from..from + width],
            );
        }
        true
    }

    pub fn render(&mut self, plan: &FramePlan, textures: &Textures) -> Result<(), GpuError> {
        validate(plan)?;
        if !plan.textures.is_empty() || plan.extent.texels() > i32::MAX as u64 / 4 {
            return Err(GpuError::Unsupported(
                "direct surface extent or offscreen layers",
            ));
        }
        self.width = plan.extent.width as usize;
        self.height = plan.extent.height as usize;
        self.pixels.resize(self.width * self.height, [0; 4]);
        if plan.passes.is_empty() {
            self.pixels.fill(pack(plan.clear.to_gpu()));
        }
        for (index, pass) in plan.passes.iter().enumerate() {
            if pass.writes != [TextureRef::Surface] {
                return Err(GpuError::Unsupported("offscreen pass"));
            }
            let clear = match pass.load {
                LoadOp::Clear(color) => Some(color),
                _ if index == 0 => Some(plan.clear),
                _ => None,
            };
            if let Some(color) = clear
                && !covers_surface(&pass.kind, plan.extent.bounds())
            {
                self.pixels.fill(pack(color.to_gpu()));
            }
            match &pass.kind {
                PassKind::SrgbaSolids { bounds, fills } => {
                    for (&bounds, &fill) in bounds.iter().zip(fills) {
                        self.solid(SolidInstance {
                            bounds,
                            fill: SolidColor::Srgba(fill),
                        });
                    }
                }
                PassKind::Solids { instances } => {
                    for &solid in instances {
                        self.solid(solid);
                    }
                }
                PassKind::Instanced {
                    shader: ShaderId::Quad,
                    instances,
                } => {
                    for quad in instances {
                        self.quad(quad);
                    }
                }
                PassKind::Glyphs {
                    ink,
                    atlas,
                    coverage,
                    instances,
                } => {
                    let atlas = textures
                        .get(*atlas)
                        .ok_or(GpuError::UnknownTexture(*atlas))?;
                    if !matches!(
                        atlas.format,
                        TextureFormat::R8Unorm | TextureFormat::Rgba8Unorm
                    ) || instances.iter().any(|instance| {
                        let rect = instance.texels;
                        rect.x < 0.0
                            || rect.y < 0.0
                            || rect.w < 1.0
                            || rect.h < 1.0
                            || rect.right() > atlas.extent.width as f32
                            || rect.bottom() > atlas.extent.height as f32
                    }) {
                        return Err(GpuError::Unsupported("glyph atlas region"));
                    }
                    let tone = coverage.tone(plan.text_tone);
                    let subpixel = *coverage == Coverage::Subpixel;
                    if ink.is_none() && !subpixel && atlas.format == TextureFormat::R8Unorm {
                        for glyph in instances {
                            if !self.mask(atlas, glyph, tone) {
                                draw_mask_glyphs(
                                    self,
                                    atlas,
                                    std::slice::from_ref(glyph),
                                    tone,
                                    false,
                                    None,
                                );
                            }
                        }
                    } else {
                        draw_mask_glyphs(self, atlas, instances, tone, subpixel, ink.as_ref());
                    }
                }
                _ => return Err(GpuError::Unsupported("pass needs the full renderer")),
            }
        }
        Ok(())
    }
}
