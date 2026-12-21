use aqua_fonts_system::raster::canvas::{
    presents_as_emoji, BrowserFamilies, BrowserGlyph, Graphemes,
};
use aqua_fonts_system::raster::{BrowserFont, BrowserMetrics, NativeBitmap};
use aqua_fonts_system::{Generic, ID};
use unicode_segmentation::UnicodeSegmentation;

use super::{
    is_hanging_blank, scaled_line_height, Cluster, Piece, RunFace, RunGlyph, ShapeContext,
    ShapedRun,
};
use crate::font::{generic_of, query_stretch, GenerationalCache};
use crate::optical::OpticalSize;
use crate::raster::{Bitmap, GlyphImage, RasterKey, SUBPIXEL_STEPS};
use crate::style::{FontFamily, FontSlant, FontStretch, TextStyle};

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct Measurement {
    id: ID,
    glyph: u16,
    size: u32,
    weight: u16,
    stretch: FontStretch,
    italic: bool,
}

pub(crate) struct Fallback {
    families: BrowserFamilies,
    revision: u32,
    glyphs: Graphemes,
    metrics: GenerationalCache<Measurement, BrowserMetrics>,
}

fn family(style: &TextStyle, text: &str) -> Generic {
    if presents_as_emoji(text) {
        return Generic::Emoji;
    }
    style
        .families
        .iter()
        .find(|name| !matches!(name, FontFamily::Named(_)))
        .map_or(Generic::SansSerif, generic_of)
}

impl Fallback {
    pub(crate) fn new() -> Self {
        Self {
            families: BrowserFamilies::default(),
            revision: 0,
            glyphs: Graphemes::default(),
            metrics: GenerationalCache::new(8192),
        }
    }

    pub(crate) fn set_families(&mut self, families: BrowserFamilies) -> bool {
        if self.families == families {
            return false;
        }
        self.families = families;
        self.revision = self.revision.wrapping_add(1);
        self.metrics.clear();
        true
    }

    fn measure(
        &mut self,
        style: &TextStyle,
        size: f32,
        text: &str,
    ) -> Option<(Measurement, BrowserMetrics)> {
        let family = family(style, text);
        let (page, glyph) = self.glyphs.glyph(text);
        let key = Measurement {
            id: ID::browser(family, page, self.revision),
            glyph,
            size: size.to_bits(),
            weight: style.weight.0,
            stretch: style.stretch,
            italic: style.slant != FontSlant::Normal,
        };
        if let Some(metrics) = self.metrics.get(&key) {
            return Some((key, *metrics));
        }
        let font = BrowserFont {
            families: &self.families,
            family,
            weight: key.weight,
            size_px: size,
            italic: key.italic,
            stretch: query_stretch(key.stretch),
        };
        let metrics = font.measure(text)?;
        self.metrics.insert(key, metrics);
        Some((key, metrics))
    }

    pub(super) fn empty_metrics(
        &mut self,
        style: &TextStyle,
        size: f32,
    ) -> Option<(f32, f32, f32)> {
        let (_, metrics) = self.measure(style, size, " ")?;
        Some((metrics.ascent, metrics.descent, metrics.ascent))
    }

    pub(super) fn shape(
        &mut self,
        piece: &Piece,
        context: &ShapeContext<'_>,
        display: &str,
        runs: &mut Vec<ShapedRun>,
        clusters: &mut Vec<Cluster>,
    ) {
        let span = &context.spans[piece.span];
        let style = &span.style;
        let size_px = (style.size_px * context.scale).max(1.0);
        let line_height = scaled_line_height(
            style.line_height_px,
            context.scale,
            context.rounded_line_height,
        );
        let piece_text = &display[piece.range.clone()];
        let measured: Vec<_> = piece_text
            .grapheme_indices(true)
            .filter_map(|(offset, text)| {
                let sample = if text == "\t" { " " } else { text };
                self.measure(style, size_px, sample)
                    .map(|(key, metrics)| (offset, text, key, metrics))
            })
            .collect();
        let spacing = match span.inline_cell_width().filter(|_| context.inline_cells) {
            Some(width) => {
                let natural: f32 = measured
                    .iter()
                    .map(|(_, _, _, metrics)| metrics.width)
                    .sum();
                (width * context.scale - natural).max(0.0) / measured.len().max(1) as f32
            }
            None => style.letter_spacing_em.unwrap_or(0.0) * size_px,
        };
        let mut previous = None;
        for (offset, text, key, metrics) in measured {
            if previous != Some(key.id) {
                runs.push(ShapedRun {
                    entry: Some(RunFace {
                        id: key.id,
                        weight: key.weight,
                        stretch: key.stretch,
                        fake_italic: key.italic,
                        optical_size: OpticalSize::Independent,
                        is_emoji: false,
                        ascent_em: metrics.ascent / size_px,
                        descent_em: metrics.descent / size_px,
                        max_width_em: metrics.width / size_px,
                        vertical_reach_em: 2.0,
                    }),
                    size_px,
                    line_height,
                    cap_height: metrics.ascent,
                    glyphs: Vec::new(),
                });
                previous = Some(key.id);
            }
            let run_index = runs.len() - 1;
            let run = &mut runs[run_index];
            let face = run
                .entry
                .as_mut()
                .expect("invariant: browser runs have font metrics");
            face.ascent_em = face.ascent_em.max(metrics.ascent / size_px);
            face.descent_em = face.descent_em.max(metrics.descent / size_px);
            face.vertical_reach_em = face
                .vertical_reach_em
                .max(face.ascent_em)
                .max(face.descent_em);
            face.max_width_em = face.max_width_em.max(metrics.width / size_px);
            let first = run.glyphs.len();
            let tab = text == "\t";
            let advance = if tab {
                8.0 * metrics.width
            } else {
                metrics.width + spacing
            };
            run.glyphs.push(RunGlyph {
                glyph_id: key.glyph,
                advance,
                x_offset: 0.0,
                y_offset: 0.0,
            });
            let start = piece.range.start + offset;
            clusters.push(Cluster::new(
                start..start + text.len(),
                advance,
                run_index,
                first..first + 1,
                piece.level,
                is_hanging_blank(text),
                tab,
            ));
        }
    }

    pub(crate) fn rasterize(
        &self,
        family: Generic,
        page: u16,
        key: &RasterKey,
    ) -> Option<GlyphImage> {
        let text = self.glyphs.text(page, key.glyph_id)?;
        let font = BrowserFont {
            families: &self.families,
            family,
            size_px: key.size_px(),
            weight: key.weight,
            stretch: query_stretch(key.stretch),
            italic: key.synthetic_italic,
        };
        let subpixel = f32::from(key.subpixel) / f32::from(SUBPIXEL_STEPS);
        let bitmap = |source: NativeBitmap| Bitmap {
            left: source.left,
            top: source.top,
            width: source.width,
            height: source.height,
            data: source.data,
        };
        Some(match font.rasterize(&text, subpixel)? {
            BrowserGlyph::Color(color) => GlyphImage::Color(bitmap(color)),
            BrowserGlyph::Mask(mask) => GlyphImage::Mask(bitmap(mask)),
        })
    }
}
