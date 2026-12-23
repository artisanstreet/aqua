#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub(crate) mod browser;

use std::ops::Range;
use std::sync::Arc;

use unicode_bidi::ParagraphBidiInfo;
use unicode_script::Script;

use crate::font::{FontEntry, FontManager, PlanKey};
use crate::raster::embolden_width;
use crate::style::{StyledSpan, TextStyle};

pub(crate) struct ShapeParams<'a> {
    pub size_px: f32,
    pub rtl: bool,
    pub features: &'a [harfrust::Feature],
    pub letter_spacing_px: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ShapedGlyph {
    pub glyph_id: u16,
    pub cluster: usize,
    pub advance: f32,
    pub x_offset: f32,
    pub y_offset: f32,
}

fn harfrust_script(script: Script) -> Option<harfrust::Script> {
    let name = script.short_name();
    let bytes: [u8; 4] = name.as_bytes().try_into().ok()?;
    harfrust::Script::from_iso15924_tag(harfrust::Tag::new(&bytes))
}

pub(crate) fn text_script(text: &str) -> Option<Script> {
    text.chars()
        .map(Script::from)
        .find(|script| !matches!(script, Script::Common | Script::Inherited | Script::Unknown))
}

fn synthetic_advance(entry: &FontEntry, size_px: f32) -> f32 {
    match entry.synthetic_bold() {
        true => embolden_width(size_px),
        false => 0.0,
    }
}

pub(crate) fn shape_run(
    fonts: &mut FontManager,
    entry: &FontEntry,
    text: &str,
    params: &ShapeParams<'_>,
) -> Vec<ShapedGlyph> {
    if text.is_empty() {
        return Vec::new();
    }
    fonts.count_shaped(text.len());
    let mut buffer = fonts.take_buffer();
    if text.contains('\t') {
        buffer.push_str(&text.replace('\t', " "));
    } else {
        buffer.push_str(text);
    }
    buffer.set_direction(if params.rtl {
        harfrust::Direction::RightToLeft
    } else {
        harfrust::Direction::LeftToRight
    });
    if text.is_ascii() {
        if text.bytes().any(|b| b.is_ascii_alphabetic()) {
            buffer.set_script(harfrust::script::LATIN);
        }
    } else if let Some(script) = text_script(text).and_then(harfrust_script) {
        buffer.set_script(script);
    }
    buffer.guess_segment_properties();
    buffer.set_flags(harfrust::BufferFlags::BEGINNING_OF_TEXT | harfrust::BufferFlags::END_OF_TEXT);
    let direction = buffer.direction();
    let script = buffer.script();
    let language = buffer.language();
    let scale = params.size_px / entry.units_per_em();
    let widening = synthetic_advance(entry, params.size_px);
    let shaped = entry.with_shaper(|shaper| {
        let fast_plan = language.is_none()
            && params.features.is_empty()
            && direction == harfrust::Direction::LeftToRight
            && script == harfrust::script::LATIN;
        let cached_plan;
        let plan_ref = if fast_plan {
            Some(entry.ltr_latin_plan(shaper).as_ref())
        } else if language.is_none() {
            cached_plan = entry.shape_plan(
                shaper,
                PlanKey::new(direction, script, params.features),
                params.features,
            );
            Some(cached_plan.as_ref())
        } else {
            None
        };
        let glyphs = shaper.shape(
            buffer,
            harfrust::ShapeOptions::new()
                .features(params.features)
                .plan(plan_ref),
        );
        let mut out = Vec::with_capacity(glyphs.len());
        for (info, position) in glyphs.glyph_infos().iter().zip(glyphs.glyph_positions()) {
            out.push(ShapedGlyph {
                glyph_id: info.glyph_id as u16,
                cluster: info.cluster as usize,
                advance: match position.x_advance {
                    0 => 0.0,
                    advance => advance as f32 * scale + widening,
                },
                x_offset: position.x_offset as f32 * scale,
                y_offset: position.y_offset as f32 * scale,
            });
        }
        (out, glyphs.clear())
    });
    let Some((mut glyphs, buffer)) = shaped else {
        return Vec::new();
    };
    fonts.return_buffer(buffer);
    if params.letter_spacing_px != 0.0 {
        let count = glyphs.len();
        for index in 0..count {
            let cluster_ends =
                index + 1 == count || glyphs[index + 1].cluster != glyphs[index].cluster;
            if cluster_ends {
                glyphs[index].advance += params.letter_spacing_px;
            }
        }
    }
    glyphs
}

const WARMUP_TEXT: &str = "The quick brown fox jumps over the lazy dog 0123456789 office fi fl ffi (){}[]<>=+-*/_.,;:!?\"'`~@#$%^&|\\";

pub(crate) fn warm_entry(entry: &FontEntry) {
    let mut buffer = harfrust::UnicodeBuffer::new();
    buffer.push_str(WARMUP_TEXT);
    buffer.set_direction(harfrust::Direction::LeftToRight);
    if let Some(script) = text_script(WARMUP_TEXT).and_then(harfrust_script) {
        buffer.set_script(script);
    }
    buffer.guess_segment_properties();
    buffer.set_flags(harfrust::BufferFlags::BEGINNING_OF_TEXT | harfrust::BufferFlags::END_OF_TEXT);
    let key = PlanKey::new(buffer.direction(), buffer.script(), &[]);
    entry.with_shaper(|shaper| {
        let plan = entry.shape_plan(shaper, key, &[]);
        shaper.shape(buffer, harfrust::ShapeOptions::new().plan(Some(&plan)));
    });
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct RunGlyph {
    pub glyph_id: u16,
    pub advance: f32,
    pub x_offset: f32,
    pub y_offset: f32,
}

pub(crate) struct RunFace {
    pub id: crate::font::FontId,
    pub weight: u16,
    pub stretch: crate::style::FontStretch,
    pub fake_italic: bool,
    pub optical_size: crate::optical::OpticalSize,
    pub is_emoji: bool,
    pub ascent_em: f32,
    pub descent_em: f32,
    pub max_width_em: f32,
    pub vertical_reach_em: f32,
}

impl From<&FontEntry> for RunFace {
    fn from(entry: &FontEntry) -> Self {
        Self {
            id: entry.id(),
            weight: entry.weight(),
            stretch: entry.stretch(),
            fake_italic: entry.fake_italic(),
            optical_size: entry.optical_size(),
            is_emoji: entry.is_emoji(),
            ascent_em: entry.ascent_em(),
            descent_em: entry.descent_em(),
            max_width_em: entry.max_width_em(),
            vertical_reach_em: entry.vertical_reach_em,
        }
    }
}

pub(crate) struct ShapedRun {
    pub entry: Option<RunFace>,
    pub size_px: f32,
    pub line_height: f32,
    pub cap_height: f32,
    pub glyphs: Vec<RunGlyph>,
}

#[derive(Clone, Debug)]
pub(crate) struct Cluster {
    start: u32,
    end: u32,
    run: u32,
    glyph_start: u32,
    glyph_end: u32,
    pub advance: f32,
    pub level: u8,
    pub blank: bool,
    pub tab: bool,
}

impl Cluster {
    pub(crate) fn new(
        bytes: Range<usize>,
        advance: f32,
        run: usize,
        glyphs: Range<usize>,
        level: u8,
        blank: bool,
        tab: bool,
    ) -> Self {
        Self {
            start: bytes.start as u32,
            end: bytes.end as u32,
            run: run as u32,
            glyph_start: glyphs.start as u32,
            glyph_end: glyphs.end as u32,
            advance,
            level,
            blank,
            tab,
        }
    }

    pub(crate) fn start(&self) -> usize {
        self.start as usize
    }

    pub(crate) fn end(&self) -> usize {
        self.end as usize
    }

    pub(crate) fn run(&self) -> usize {
        self.run as usize
    }

    pub(crate) fn glyphs(&self) -> Range<usize> {
        self.glyph_start as usize..self.glyph_end as usize
    }
}

pub(crate) struct ShapedParagraph {
    pub start: usize,
    pub end: usize,
    pub base_rtl: bool,
    pub clusters: Vec<Cluster>,
    pub runs: Vec<ShapedRun>,
    pub empty_line_height: f32,
    pub empty_ascent: f32,
    pub empty_descent: f32,
    pub empty_cap_height: f32,
    pub breaks: std::sync::OnceLock<Vec<usize>>,
}

pub(crate) struct SpanText {
    pub range: Range<usize>,
}

pub(crate) struct ShapeContext<'a> {
    pub spans: &'a [StyledSpan],
    pub span_ranges: &'a [SpanText],
    pub scale: f32,
    pub rounded_line_height: bool,
    pub inline_cells: bool,
}

impl ShapeContext<'_> {
    fn cell_width(&self, span: &StyledSpan) -> Option<f32> {
        span.inline_cell_width()
            .filter(|_| self.inline_cells)
            .map(|width| width * self.scale)
    }
}

pub(crate) fn scaled_line_height(height: f32, scale: f32, encoded: bool) -> f32 {
    let height = height * scale;
    if encoded {
        (height.abs() - 0.5).ceil().copysign(height).max(1.0)
    } else {
        height.max(1.0)
    }
}

fn is_hanging_blank(grapheme: &str) -> bool {
    grapheme
        .chars()
        .all(|ch| ch.is_whitespace() && !matches!(ch, '\u{00a0}' | '\u{202f}' | '\u{2007}'))
}

fn style_features(
    style: &TextStyle,
    fallback: bool,
    letter_spacing: bool,
) -> Vec<harfrust::Feature> {
    let mut features = Vec::new();
    if fallback && style.families.len() <= 1 {
        return features;
    }
    if letter_spacing {
        for tag in [b"liga", b"clig"] {
            features.push(harfrust::Feature::new(harfrust::Tag::new(tag), 0, ..));
        }
    }
    for feature in &style.font_features {
        features.push(harfrust::Feature::new(
            harfrust::Tag::new(&feature.tag),
            feature.value,
            ..,
        ));
    }
    features
}

struct Piece {
    span: usize,
    range: Range<usize>,
    entry: Option<Arc<FontEntry>>,
    fallback: bool,
    level: u8,
}

fn is_real_script(script: Script) -> bool {
    !matches!(script, Script::Common | Script::Inherited | Script::Unknown)
}

fn split_pieces(
    fonts: &mut FontManager,
    context: &ShapeContext<'_>,
    display: &str,
    range: &Range<usize>,
    first_span: usize,
    level_at: &dyn Fn(usize) -> u8,
) -> Vec<Piece> {
    debug_assert_eq!(
        first_span,
        context
            .span_ranges
            .partition_point(|span| span.range.end <= range.start)
    );
    if range.is_empty() {
        return Vec::new();
    }
    let mut pieces = Vec::new();
    for (offset, span) in context.spans[first_span..].iter().enumerate() {
        let index = first_span + offset;
        let span_range = &context.span_ranges[index].range;
        if span_range.start >= range.end {
            break;
        }
        let from = span_range.start.max(range.start);
        let to = span_range.end.min(range.end);
        if from >= to {
            continue;
        }
        for (font_range, entry, fallback) in fonts.font_runs(&display[from..to], &span.style) {
            let font_from = from + font_range.start;
            let font_to = from + font_range.end;
            let mut start = font_from;
            let mut current_level = level_at(font_from - range.start);
            let mut current_script: Option<Script> = None;
            for (offset, character) in display[font_from..font_to].char_indices() {
                let position = font_from + offset;
                let level = level_at(position - range.start);
                let script = Script::from(character);
                let script_changes =
                    is_real_script(script) && current_script.is_some_and(|known| known != script);
                if position > start && (level != current_level || script_changes) {
                    pieces.push(Piece {
                        span: index,
                        range: start..position,
                        entry: entry.clone(),
                        fallback,
                        level: current_level,
                    });
                    start = position;
                    current_level = level;
                    current_script = None;
                }
                if is_real_script(script) {
                    current_script = Some(script);
                }
            }
            if start < font_to {
                pieces.push(Piece {
                    span: index,
                    range: start..font_to,
                    entry,
                    fallback,
                    level: current_level,
                });
            }
        }
    }
    pieces
}

pub(crate) fn shape_paragraph(
    fonts: &mut FontManager,
    context: &ShapeContext<'_>,
    display: &str,
    range: Range<usize>,
    first_span: usize,
) -> ShapedParagraph {
    debug_assert_eq!(
        first_span,
        context
            .span_ranges
            .partition_point(|span| span.range.end <= range.start)
    );
    let text = &display[range.clone()];
    let bidi: Option<(Vec<u8>, bool)> = text
        .chars()
        .any(|ch| ch >= '\u{0590}')
        .then(|| ParagraphBidiInfo::new(text, None))
        .map(|info| {
            (
                info.levels.iter().map(|level| level.number()).collect(),
                info.paragraph_level.is_rtl(),
            )
        });
    let base_rtl = bidi.as_ref().is_some_and(|(_, rtl)| *rtl);
    let level_at = |offset: usize| -> u8 {
        bidi.as_ref()
            .map_or(0, |(levels, _)| levels.get(offset).copied().unwrap_or(0))
    };

    let pieces = split_pieces(fonts, context, display, &range, first_span, &level_at);
    let mut runs: Vec<ShapedRun> = Vec::new();
    let mut clusters: Vec<Cluster> = Vec::new();
    for piece in pieces {
        let Some(entry) = piece.entry.clone() else {
            #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
            fonts
                .browser
                .shape(&piece, context, display, &mut runs, &mut clusters);
            continue;
        };
        let span = &context.spans[piece.span];
        let size_px = (span.style.size_px * context.scale).max(1.0);
        let line_height = scaled_line_height(
            span.style.line_height_px,
            context.scale,
            context.rounded_line_height,
        );
        let piece_text = &display[piece.range.clone()];
        let rtl = piece.level % 2 == 1;
        let tracking = span.style.letter_spacing_em.unwrap_or(0.0) * size_px;
        let features = style_features(&span.style, piece.fallback, tracking != 0.0);
        let spacing = entry.tracking_em().mul_add(size_px, tracking);
        let mut shaped = shape_run(
            fonts,
            &entry,
            piece_text,
            &ShapeParams {
                size_px,
                rtl,
                features: &features,
                letter_spacing_px: spacing,
            },
        );
        if let Some(width) = context.cell_width(span) {
            let natural: f32 = shaped.iter().map(|glyph| glyph.advance).sum();
            if let Some(last) = shaped.last_mut() {
                last.advance += (width - natural).max(0.0);
            }
        }
        let mut groups: Vec<&[ShapedGlyph]> = Vec::new();
        let mut group_start = 0;
        for index in 1..=shaped.len() {
            if index == shaped.len() || shaped[index].cluster != shaped[group_start].cluster {
                groups.push(&shaped[group_start..index]);
                group_start = index;
            }
        }
        if rtl {
            groups.reverse();
        }
        let run_index = runs.len();
        let mut run_glyphs: Vec<RunGlyph> = Vec::with_capacity(shaped.len());
        for (position, group) in groups.iter().enumerate() {
            let start = if position == 0 {
                piece.range.start
            } else {
                piece.range.start + group[0].cluster
            };
            let end = groups
                .get(position + 1)
                .map_or(piece.range.end, |next| piece.range.start + next[0].cluster);
            let slice = &display[start..end];
            let first = run_glyphs.len();
            run_glyphs.extend(group.iter().map(|glyph| RunGlyph {
                glyph_id: glyph.glyph_id,
                advance: glyph.advance,
                x_offset: glyph.x_offset,
                y_offset: glyph.y_offset,
            }));
            let tab = slice == "\t";
            let advance = if tab {
                let space = entry.space_em() * size_px + synthetic_advance(&entry, size_px);
                8.0 * (space + spacing)
            } else {
                group.iter().map(|glyph| glyph.advance).sum()
            };
            clusters.push(Cluster::new(
                start..end,
                advance,
                run_index,
                first..run_glyphs.len(),
                piece.level,
                is_hanging_blank(slice),
                tab,
            ));
        }
        let cap_height = match piece.fallback {
            true => fonts.primary(&span.style).unwrap_or_else(|| entry.clone()),
            false => entry.clone(),
        }
        .cap_height_em()
            * size_px;
        runs.push(ShapedRun {
            entry: Some(RunFace::from(entry.as_ref())),
            size_px,
            line_height,
            cap_height,
            glyphs: run_glyphs,
        });
    }
    let empty_span = first_span.min(context.spans.len().saturating_sub(1));
    let empty_line_height = context.spans.get(empty_span).map_or(
        scaled_line_height(22.0, context.scale, context.rounded_line_height),
        |span| {
            scaled_line_height(
                span.style.line_height_px,
                context.scale,
                context.rounded_line_height,
            )
        },
    );
    let (empty_ascent, empty_descent, empty_cap_height) = context
        .spans
        .get(empty_span)
        .and_then(|span| {
            let size = (span.style.size_px * context.scale).max(1.0);
            let metrics = fonts.primary(&span.style).map(|entry| {
                (
                    entry.ascent_em() * size,
                    entry.descent_em() * size,
                    entry.cap_height_em() * size,
                )
            });
            #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
            let metrics = metrics.or_else(|| fonts.browser.empty_metrics(&span.style, size));
            metrics
        })
        .unwrap_or((0.0, 0.0, 0.0));
    clusters.shrink_to_fit();
    runs.shrink_to_fit();
    ShapedParagraph {
        start: range.start,
        end: range.end,
        base_rtl,
        clusters,
        runs,
        empty_line_height,
        empty_ascent,
        empty_descent,
        empty_cap_height,
        breaks: std::sync::OnceLock::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::paragraph_ranges;
    use crate::style::FontWeight;

    fn reference_split_pieces(
        fonts: &mut FontManager,
        context: &ShapeContext<'_>,
        display: &str,
        range: &Range<usize>,
        level_at: &dyn Fn(usize) -> u8,
    ) -> Vec<Piece> {
        let mut pieces = Vec::new();
        for (index, span) in context.spans.iter().enumerate() {
            let span_range = &context.span_ranges[index].range;
            let from = span_range.start.max(range.start);
            let to = span_range.end.min(range.end);
            if from >= to {
                continue;
            }
            for (font_range, entry, fallback) in fonts.font_runs(&display[from..to], &span.style) {
                let font_from = from + font_range.start;
                let font_to = from + font_range.end;
                let mut start = font_from;
                let mut current_level = level_at(font_from - range.start);
                let mut current_script: Option<Script> = None;
                for (offset, character) in display[font_from..font_to].char_indices() {
                    let position = font_from + offset;
                    let level = level_at(position - range.start);
                    let script = Script::from(character);
                    let script_changes = is_real_script(script)
                        && current_script.is_some_and(|known| known != script);
                    if position > start && (level != current_level || script_changes) {
                        pieces.push(Piece {
                            span: index,
                            range: start..position,
                            entry: entry.clone(),
                            fallback,
                            level: current_level,
                        });
                        start = position;
                        current_level = level;
                        current_script = None;
                    }
                    if is_real_script(script) {
                        current_script = Some(script);
                    }
                }
                if start < font_to {
                    pieces.push(Piece {
                        span: index,
                        range: start..font_to,
                        entry,
                        fallback,
                        level: current_level,
                    });
                }
            }
        }
        pieces
    }

    fn piece_summary(pieces: &[Piece]) -> Vec<(usize, Range<usize>, bool, u8)> {
        pieces
            .iter()
            .map(|piece| (piece.span, piece.range.clone(), piece.fallback, piece.level))
            .collect()
    }

    fn assert_shaping_matches_reference(fonts: &mut FontManager, spans: &[StyledSpan]) {
        let mut display = String::new();
        let mut span_ranges = Vec::with_capacity(spans.len());
        let mut offset = 0;
        for span in spans {
            display.push_str(&span.text);
            let len = span.text.len();
            span_ranges.push(SpanText {
                range: offset..offset + len,
            });
            offset += len;
        }
        let context = ShapeContext {
            spans,
            span_ranges: &span_ranges,
            scale: 1.0,
            rounded_line_height: false,
            inline_cells: true,
        };
        let level_at = |_: usize| 0u8;
        let mut span_cursor = 0;
        for range in paragraph_ranges(&display) {
            while span_cursor < span_ranges.len()
                && span_ranges[span_cursor].range.end <= range.start
            {
                span_cursor += 1;
            }
            let actual_pieces =
                split_pieces(fonts, &context, &display, &range, span_cursor, &level_at);
            let expected_pieces =
                reference_split_pieces(fonts, &context, &display, &range, &level_at);
            assert_eq!(
                piece_summary(&actual_pieces),
                piece_summary(&expected_pieces),
                "piece mismatch for range {range:?}"
            );

            let expected_empty_span = context
                .span_ranges
                .iter()
                .position(|span| span.range.end > range.start)
                .unwrap_or(context.spans.len().saturating_sub(1));
            let actual_empty_span = span_cursor.min(context.spans.len().saturating_sub(1));
            assert_eq!(
                actual_empty_span, expected_empty_span,
                "empty_span mismatch for range {range:?}"
            );

            let shaped = shape_paragraph(fonts, &context, &display, range.clone(), span_cursor);
            let expected_line_height = context.spans.get(expected_empty_span).map_or(
                scaled_line_height(22.0, context.scale, context.rounded_line_height),
                |span| {
                    scaled_line_height(
                        span.style.line_height_px,
                        context.scale,
                        context.rounded_line_height,
                    )
                },
            );
            assert_eq!(
                shaped.empty_line_height.to_bits(),
                expected_line_height.to_bits(),
                "empty_line_height mismatch for range {range:?}"
            );
        }
    }

    fn styled(line_height_px: f32, bold: bool) -> TextStyle {
        TextStyle {
            weight: if bold {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            },
            line_height_px,
            ..TextStyle::default()
        }
    }

    #[test]
    fn split_pieces_and_empty_span_match_full_scan_across_edge_cases() {
        let mut fonts = FontManager::new();
        let s18 = styled(18.0, false);
        let s24 = styled(24.0, true);
        let s30 = styled(30.0, false);

        assert_shaping_matches_reference(
            &mut fonts,
            &[
                StyledSpan::new("fn ", s24.clone()),
                StyledSpan::new("main()", s18.clone()),
                StyledSpan::new(" {\n  a\n  b", s30.clone()),
                StyledSpan::new("\n}", s24.clone()),
            ],
        );

        for spans in [
            vec![StyledSpan::new("\n", s18.clone())],
            vec![
                StyledSpan::new("\n", s24.clone()),
                StyledSpan::new("\n", s30.clone()),
                StyledSpan::new("mid", s18.clone()),
                StyledSpan::new("\n\n", s24.clone()),
            ],
            vec![
                StyledSpan::new("end", s18.clone()),
                StyledSpan::new("\n", s30.clone()),
            ],
            vec![
                StyledSpan::new("end", s18.clone()),
                StyledSpan::new("\r", s30.clone()),
            ],
            vec![
                StyledSpan::new("end", s18.clone()),
                StyledSpan::new("\r\n", s30.clone()),
            ],
        ] {
            assert_shaping_matches_reference(&mut fonts, &spans);
        }

        for spans in [
            vec![],
            vec![StyledSpan::new("", s18.clone())],
            vec![
                StyledSpan::new("", s24.clone()),
                StyledSpan::new("ab", s18.clone()),
                StyledSpan::new("", s30.clone()),
                StyledSpan::new("cd\n", s24.clone()),
                StyledSpan::new("", s18.clone()),
                StyledSpan::new("ef", s30.clone()),
                StyledSpan::new("", s24.clone()),
            ],
        ] {
            assert_shaping_matches_reference(&mut fonts, &spans);
        }

        assert_shaping_matches_reference(
            &mut fonts,
            &[
                StyledSpan::new("first\r", s18),
                StyledSpan::new("\nsecond", s24.clone()),
                StyledSpan::new("\r", s30),
                StyledSpan::new("\n\r\nlast\r\n", s24),
            ],
        );
    }
}
