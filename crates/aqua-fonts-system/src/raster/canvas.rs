use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use harfrust::{BufferFlags, Shaper, UnicodeBuffer};
use icu_properties::{
    props::{DefaultIgnorableCodePoint, EmojiPresentation, GeneralCategory, GeneralCategoryGroup},
    CodePointMapData, CodePointSetData,
};
use skrifa::raw::tables::gsub::{SingleSubst, SubstitutionSubtables};
use skrifa::raw::{FileRef, ReadError, TableProvider};
use skrifa::{FontRef, MetadataProvider, Tag};

use super::{Ink, NativeBitmap, NativeGlyph};
use crate::Generic;

const LUMINANCE_BANDS: u8 = 8;

const LIGATING: [[u8; 4]; 4] = [*b"ccmp", *b"clig", *b"liga", *b"rlig"];

const JOINER: char = '\u{200D}';

#[derive(Clone, Copy)]
enum Form {
    Initial,
    Medial,
    Final,
}

impl Form {
    fn of(feature: Tag) -> Option<Self> {
        match &feature.to_be_bytes() {
            b"init" => Some(Self::Initial),
            b"medi" => Some(Self::Medial),
            b"fina" => Some(Self::Final),
            _ => None,
        }
    }

    fn text(self, character: &str) -> String {
        match self {
            Self::Initial => format!("{character}{JOINER}"),
            Self::Medial => format!("{JOINER}{character}{JOINER}"),
            Self::Final => format!("{JOINER}{character}"),
        }
    }
}

fn drawn_alone(ch: char) -> bool {
    !ch.is_control()
        && !ch.is_whitespace()
        && !CodePointSetData::new::<DefaultIgnorableCodePoint>().contains(ch)
        && !CodePointSetData::new::<EmojiPresentation>().contains(ch)
        && !GeneralCategoryGroup::Mark.contains(CodePointMapData::<GeneralCategory>::new().get(ch))
}

pub struct CanvasTexts {
    singles: HashMap<u16, char>,
    sequences: HashMap<u16, Vec<String>>,
}

impl CanvasTexts {
    pub fn of(font: &FontRef<'_>) -> Result<Self, ReadError> {
        let mut singles: HashMap<u16, char> = HashMap::new();
        for (codepoint, glyph) in font.charmap().mappings() {
            if let Some(character) = char::from_u32(codepoint).filter(|ch| drawn_alone(*ch))
                && let Ok(glyph) = u16::try_from(glyph.to_u32())
                && glyph != 0
            {
                singles
                    .entry(glyph)
                    .and_modify(|first| *first = (*first).min(character))
                    .or_insert(character);
            }
        }
        let mut sequences: HashMap<u16, Vec<String>> = HashMap::new();
        if font.data_for_tag(Tag::new(b"GSUB")).is_some() {
            for (glyph, text) in shaped_texts(font, &singles)? {
                if glyph != 0 {
                    sequences.entry(glyph).or_default().push(text);
                }
            }
        }
        Ok(Self { singles, sequences })
    }

    pub fn text(&self, shaper: &Shaper<'_>, glyph_id: u16) -> Option<String> {
        self.sequences
            .get(&glyph_id)
            .into_iter()
            .flatten()
            .find(|text| forms(shaper, text, glyph_id))
            .cloned()
            .or_else(|| {
                let ch = self.singles.get(&glyph_id)?;
                let text = ch.to_string();
                forms(shaper, &text, glyph_id).then_some(text)
            })
    }
}

fn shaped_texts(
    font: &FontRef<'_>,
    singles: &HashMap<u16, char>,
) -> Result<Vec<(u16, String)>, skrifa::raw::ReadError> {
    let gsub = font.gsub()?;
    let lookups = gsub.lookup_list()?;
    let features = gsub.feature_list()?;
    let mut texts = Vec::new();
    for record in features.feature_records() {
        let tag = record.feature_tag();
        let form = Form::of(tag);
        if form.is_none() && !LIGATING.contains(&tag.to_be_bytes()) {
            continue;
        }
        for index in record
            .feature(features.offset_data())?
            .lookup_list_indices()
        {
            match (
                lookups.lookups().get(index.get().into())?.subtables()?,
                form,
            ) {
                (SubstitutionSubtables::Ligature(subtables), None) => {
                    for subtable in subtables.iter() {
                        ligature_texts(&subtable?, singles, &mut texts)?;
                    }
                }
                (SubstitutionSubtables::Single(subtables), Some(form)) => {
                    for subtable in subtables.iter() {
                        form_texts(&subtable?, form, singles, &mut texts)?;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(texts)
}

fn ligature_texts(
    subtable: &skrifa::raw::tables::gsub::LigatureSubstFormat1<'_>,
    singles: &HashMap<u16, char>,
    texts: &mut Vec<(u16, String)>,
) -> Result<(), skrifa::raw::ReadError> {
    for (first, set) in subtable
        .coverage()?
        .iter()
        .zip(subtable.ligature_sets().iter())
    {
        for ligature in set?.ligatures().iter() {
            let ligature = ligature?;
            let text: Option<String> = std::iter::once(first)
                .chain(
                    ligature
                        .component_glyph_ids()
                        .iter()
                        .map(|glyph| glyph.get()),
                )
                .map(|glyph| singles.get(&glyph.to_u16()))
                .collect();
            texts.extend(text.map(|text| (ligature.ligature_glyph().to_u16(), text)));
        }
    }
    Ok(())
}

fn form_texts(
    subtable: &SingleSubst<'_>,
    form: Form,
    singles: &HashMap<u16, char>,
    texts: &mut Vec<(u16, String)>,
) -> Result<(), skrifa::raw::ReadError> {
    let mut push = |from: u16, to: u16| {
        if let Some(character) = singles.get(&from) {
            texts.push((to, form.text(&character.to_string())));
        }
    };
    match subtable {
        SingleSubst::Format1(table) => {
            let delta = table.delta_glyph_id();
            for from in table.coverage()?.iter() {
                push(from.to_u16(), from.to_u16().wrapping_add_signed(delta));
            }
        }
        SingleSubst::Format2(table) => {
            for (from, to) in table
                .coverage()?
                .iter()
                .zip(table.substitute_glyph_ids().iter())
            {
                push(from.to_u16(), to.get().to_u16());
            }
        }
    }
    Ok(())
}

fn forms(shaper: &Shaper<'_>, text: &str, glyph_id: u16) -> bool {
    let mut buffer = UnicodeBuffer::new();
    buffer.push_str(text);
    buffer.guess_segment_properties();
    buffer.set_flags(
        BufferFlags::BEGINNING_OF_TEXT
            | BufferFlags::END_OF_TEXT
            | BufferFlags::REMOVE_DEFAULT_IGNORABLES,
    );
    let shaped = shaper.shape(buffer, harfrust::ShapeOptions::new());
    matches!((shaped.glyph_infos(), shaped.glyph_positions()),
        ([glyph], [position]) if glyph.glyph_id == u32::from(glyph_id)
            && position.x_advance != 0 && position.x_offset == 0 && position.y_offset == 0)
}

pub fn standalone(bytes: &[u8], index: u32) -> Result<Cow<'_, [u8]>, ReadError> {
    let font = match FileRef::new(bytes)? {
        FileRef::Font(_) if index == 0 => return Ok(Cow::Borrowed(bytes)),
        FileRef::Font(_) => return Err(ReadError::InvalidCollectionIndex(index)),
        FileRef::Collection(collection) => collection.get(index)?,
    };
    let directory = &font.table_directory;
    let records = directory.table_records();
    let mut file = Vec::new();
    file.extend(directory.sfnt_version().to_be_bytes());
    for value in [
        directory.num_tables(),
        directory.search_range(),
        directory.entry_selector(),
        directory.range_shift(),
    ] {
        file.extend(value.to_be_bytes());
    }
    file.resize(12 + records.len() * 16, 0);
    let mut adjustment = None;
    for (record, at) in records.iter().zip((12..).step_by(16)) {
        let start = record.offset() as usize;
        let length = record.length() as usize;
        let end = start.checked_add(length).ok_or(ReadError::OutOfBounds)?;
        let table = bytes.get(start..end).ok_or(ReadError::OutOfBounds)?;
        if file.len().saturating_add(length) > bytes.len() {
            return Err(ReadError::InvalidArrayLen);
        }
        let offset = file.len();
        file[at..at + 4].copy_from_slice(&record.tag().to_be_bytes());
        file[at + 4..at + 8].copy_from_slice(&record.checksum().to_be_bytes());
        file[at + 8..at + 12].copy_from_slice(&(offset as u32).to_be_bytes());
        file[at + 12..at + 16].copy_from_slice(&record.length().to_be_bytes());
        file.extend_from_slice(table);
        if record.tag() == Tag::new(b"head") {
            let field = offset + 8..offset + 12;
            file.get_mut(field.clone())
                .ok_or(ReadError::OutOfBounds)?
                .fill(0);
            adjustment = Some(field);
        }
        file.resize(file.len().next_multiple_of(4), 0);
    }
    let adjustment = adjustment.ok_or(ReadError::TableIsMissing(Tag::new(b"head")))?;
    let checksum = file.as_chunks::<4>().0.iter().fold(0_u32, |sum, word| {
        sum.wrapping_add(u32::from_be_bytes(*word))
    });
    file[adjustment].copy_from_slice(&0xB1B0_AFBA_u32.wrapping_sub(checksum).to_be_bytes());
    Ok(Cow::Owned(file))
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

const COMPOUND: u32 = char::MAX as u32 + 1;
const PAGE_SIZE: u32 = u16::MAX as u32;

#[derive(Default)]
pub struct Graphemes {
    compound: Vec<Arc<str>>,
    indices: HashMap<Arc<str>, u32>,
}

impl Graphemes {
    pub fn glyph(&mut self, text: &str) -> (u16, u16) {
        let mut chars = text.chars();
        let first = chars.next().expect("invariant: a grapheme is not empty");
        let index = if chars.next().is_none() {
            u32::from(first)
        } else if let Some(index) = self.indices.get(text) {
            *index
        } else {
            let text = Arc::<str>::from(text);
            let index = COMPOUND + self.compound.len() as u32;
            self.compound.push(Arc::clone(&text));
            self.indices.insert(text, index);
            index
        };
        ((index / PAGE_SIZE) as u16, (index % PAGE_SIZE) as u16 + 1)
    }

    pub fn text(&self, page: u16, glyph_id: u16) -> Option<Cow<'_, str>> {
        let index = u32::from(page) * PAGE_SIZE + u32::from(glyph_id.checked_sub(1)?);
        if index < COMPOUND {
            Some(Cow::Owned(char::from_u32(index)?.to_string()))
        } else {
            Some(Cow::Borrowed(
                self.compound.get((index - COMPOUND) as usize)?,
            ))
        }
    }
}

pub fn presents_as_emoji(text: &str) -> bool {
    !text.contains('\u{fe0e}')
        && (text.contains('\u{fe0f}')
            || text
                .chars()
                .any(|ch| CodePointSetData::new::<EmojiPresentation>().contains(ch)))
}

pub enum BrowserGlyph {
    Mask(NativeBitmap),
    Color(NativeBitmap),
}

pub fn transparent(mut rgba: Vec<u8>, frame: CanvasFrame) -> BrowserGlyph {
    let bitmap = |data| NativeBitmap {
        left: frame.left,
        top: frame.top,
        width: frame.width,
        height: frame.height,
        data,
    };
    let pixels = rgba.as_chunks_mut::<4>().0;
    if pixels
        .iter()
        .all(|pixel| pixel[3] == 0 || pixel[..3] == [255; 3])
    {
        return BrowserGlyph::Mask(bitmap(pixels.iter().map(|pixel| pixel[3]).collect()));
    }
    for pixel in pixels {
        let alpha = u16::from(pixel[3]);
        for channel in &mut pixel[..3] {
            *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
    BrowserGlyph::Color(bitmap(rgba))
}

const FAMILIES: &[(Generic, &str, &str)] = &[
    (Generic::SansSerif, "SegoeUI", "Segoe UI"),
    (Generic::SansSerif, "HelveticaNeue", "Helvetica Neue"),
    (Generic::SansSerif, "NotoSans-Regular", "Noto Sans"),
    (Generic::SansSerif, "DejaVuSans", "DejaVu Sans"),
    (Generic::SansSerif, "LiberationSans", "Liberation Sans"),
    (Generic::SansSerif, "ArialMT", "Arial"),
    (Generic::SansSerif, "PingFangSC-Regular", "PingFang SC"),
    (Generic::SansSerif, "MicrosoftYaHei", "Microsoft YaHei"),
    (Generic::SansSerif, "YuGothic-Regular", "Yu Gothic"),
    (Generic::SansSerif, "MalgunGothic", "Malgun Gothic"),
    (
        Generic::SansSerif,
        "NotoSansCJKsc-Regular",
        "Noto Sans CJK SC",
    ),
    (
        Generic::SansSerif,
        "NotoSansCJKjp-Regular",
        "Noto Sans CJK JP",
    ),
    (
        Generic::SansSerif,
        "NotoSansCJKkr-Regular",
        "Noto Sans CJK KR",
    ),
    (Generic::SansSerif, "WenQuanYiZenHei", "WenQuanYi Zen Hei"),
    (Generic::Serif, "TimesNewRomanPSMT", "Times New Roman"),
    (Generic::Serif, "NotoSerif-Regular", "Noto Serif"),
    (Generic::Serif, "DejaVuSerif", "DejaVu Serif"),
    (Generic::Serif, "LiberationSerif", "Liberation Serif"),
    (Generic::Monospace, "CascadiaMono", "Cascadia Mono"),
    (Generic::Monospace, "Menlo-Regular", "Menlo"),
    (Generic::Monospace, "DejaVuSansMono", "DejaVu Sans Mono"),
    (Generic::Monospace, "LiberationMono", "Liberation Mono"),
    (Generic::Emoji, "AppleColorEmoji", "Apple Color Emoji"),
    (Generic::Emoji, "SegoeUIEmoji", "Segoe UI Emoji"),
    (Generic::Emoji, "NotoColorEmoji", "Noto Color Emoji"),
];

fn generic_name(family: Generic) -> &'static str {
    match family {
        Generic::SansSerif => "sans-serif",
        Generic::Serif => "serif",
        Generic::Monospace => "monospace",
        Generic::Cursive => "cursive",
        Generic::Fantasy => "fantasy",
        Generic::Emoji => "emoji, sans-serif",
    }
}

#[derive(Default, PartialEq, Eq)]
pub struct BrowserFamilies(HashMap<Generic, String>);

impl BrowserFamilies {
    pub fn postscript_names() -> impl Iterator<Item = &'static str> {
        FAMILIES.iter().map(|(_, name, _)| *name)
    }

    pub fn available(names: &[String]) -> Self {
        let mut preferred = HashMap::<Generic, String>::new();
        for &(generic, name, family) in FAMILIES {
            if names.iter().any(|local| local == name) {
                let list = preferred.entry(generic).or_default();
                list.push('"');
                list.push_str(family);
                list.push_str("\", ");
            }
        }
        for (generic, list) in &mut preferred {
            list.push_str(generic_name(*generic));
        }
        Self(preferred)
    }

    pub fn css(&self, generic: Generic) -> &str {
        self.0
            .get(&generic)
            .map_or(generic_name(generic), String::as_str)
    }
}
