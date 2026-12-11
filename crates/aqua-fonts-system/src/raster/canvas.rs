use std::collections::HashMap;
use std::ops::RangeInclusive;

use skrifa::{FontRef, MetadataProvider};

use super::{Ink, NativeBitmap, NativeGlyph};

const LUMINANCE_BANDS: u8 = 8;

const DRAWN_ALONE: [RangeInclusive<u32>; 16] = [
    0x0021..=0x007E,
    0x00A0..=0x00AC,
    0x00AE..=0x02FF,
    0x0370..=0x0482,
    0x048A..=0x058F,
    0x1E00..=0x1FFF,
    0x2010..=0x2027,
    0x2030..=0x205E,
    0x2070..=0x20CF,
    0x2100..=0x2BFF,
    0x2C60..=0x2C7F,
    0x3000..=0x30FF,
    0x3400..=0x9FFF,
    0xA720..=0xA7FF,
    0xAC00..=0xD7A3,
    0xFF01..=0xFFEF,
];

pub struct CanvasCharacters {
    by_glyph: HashMap<u16, char>,
}

impl CanvasCharacters {
    pub fn of(font: &FontRef<'_>) -> Self {
        let mut by_glyph = HashMap::new();
        font.charmap()
            .mappings()
            .filter(|(codepoint, _)| DRAWN_ALONE.iter().any(|range| range.contains(codepoint)))
            .filter_map(|(codepoint, glyph)| {
                Some((
                    u16::try_from(glyph.to_u32()).ok()?,
                    char::from_u32(codepoint)?,
                ))
            })
            .for_each(|(glyph, character)| {
                by_glyph
                    .entry(glyph)
                    .and_modify(|first: &mut char| *first = (*first).min(character))
                    .or_insert(character);
            });
        Self { by_glyph }
    }

    pub fn character(&self, glyph_id: u16) -> Option<char> {
        self.by_glyph.get(&glyph_id).copied()
    }
}

pub fn ink_band(luminance: f32) -> Ink {
    let level = (luminance.clamp(0.0, 1.0) * 255.0).round() as u8;
    Ink::Band(level / (u8::MAX / LUMINANCE_BANDS + 1))
}

pub fn ink_grey(ink: Ink) -> u8 {
    let band = match ink {
        Ink::Any => LUMINANCE_BANDS - 1,
        Ink::Band(band) if band < LUMINANCE_BANDS => band,
        Ink::Band(band) => unreachable!("invariant: canvas ink band {band} comes from ink_band"),
    };
    (band << 5) | (band << 2) | (band >> 1)
}

pub fn paper_for(ink: u8) -> u8 {
    match ink > u8::MAX / 2 {
        true => 0,
        false => u8::MAX,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CanvasFrame {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

pub fn recover(rgba: &[u8], ink: u8, frame: CanvasFrame) -> NativeGlyph {
    let paper = paper_for(ink);
    let span = f32::from(ink) - f32::from(paper);
    let coverage = |level: u8| {
        (((f32::from(level) - f32::from(paper)) / span).clamp(0.0, 1.0) * 255.0).round() as u8
    };
    let pixels = rgba.as_chunks::<4>().0;
    let bitmap = |data| NativeBitmap {
        left: frame.left,
        top: frame.top,
        width: frame.width,
        height: frame.height,
        data,
    };
    match pixels
        .iter()
        .any(|pixel| pixel[0] != pixel[1] || pixel[1] != pixel[2])
    {
        true => NativeGlyph::SubpixelRgb(bitmap(
            pixels
                .iter()
                .flat_map(|pixel| [coverage(pixel[0]), coverage(pixel[1]), coverage(pixel[2])])
                .collect(),
        )),
        false => NativeGlyph::Gray(bitmap(
            pixels.iter().map(|pixel| coverage(pixel[1])).collect(),
        )),
    }
}
