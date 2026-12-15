use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

use aqua_media::hash::{FastHasher, FastMap};

use crate::shape::{ShapeContext, ShapedParagraph};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ParagraphKey(u64, u64);

const SALT: u64 = 0x9e37_79b9_7f4a_7c15;

pub(crate) fn paragraph_key(
    context: &ShapeContext<'_>,
    display: &str,
    range: &Range<usize>,
    first_span: usize,
    fonts_revision: u64,
) -> ParagraphKey {
    debug_assert_eq!(
        first_span,
        context
            .span_ranges
            .partition_point(|span| span.range.end <= range.start)
    );
    let mut first = FastHasher::default();
    let mut second = FastHasher::default();
    second.write_u64(SALT);
    for hasher in [&mut first, &mut second] {
        feed(hasher, context, display, range, first_span, fonts_revision);
    }
    ParagraphKey(first.finish(), second.finish())
}

fn feed(
    hasher: &mut FastHasher,
    context: &ShapeContext<'_>,
    display: &str,
    range: &Range<usize>,
    first_span: usize,
    fonts_revision: u64,
) {
    hasher.write_u64(fonts_revision);
    hasher.write_u32(context.scale.to_bits());
    hasher.write_u8(u8::from(context.rounded_line_height) | u8::from(context.inline_cells) << 1);
    hasher.write_usize(range.start);
    display[range.clone()].hash(hasher);
    for (offset, span) in context.spans[first_span..].iter().enumerate() {
        let index = first_span + offset;
        let span_range = &context.span_ranges[index].range;
        if !range.is_empty() && span_range.start >= range.end {
            break;
        }
        let from = span_range.start.max(range.start);
        let to = span_range.end.min(range.end);
        let first_empty_span = range.is_empty() && span_range.end > range.start;
        if from >= to && !first_empty_span {
            continue;
        }
        hasher.write_usize(index);
        hasher.write_usize(from.saturating_sub(range.start));
        hasher.write_usize(to.saturating_sub(range.start));
        span.style.shaping_hash(hasher);
        span.inline_cell_width().map(f32::to_bits).hash(hasher);
        if first_empty_span {
            break;
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShapeCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub entries: usize,
    pub bytes: usize,
    pub rotations: u64,
}

pub const SHAPE_CACHE_BUDGET_BYTES: usize = 1024 * 1024;

pub(crate) struct ShapeCache {
    current: FastMap<ParagraphKey, Arc<ShapedParagraph>>,
    previous: FastMap<ParagraphKey, Arc<ShapedParagraph>>,
    current_bytes: usize,
    budget: usize,
    hits: u64,
    misses: u64,
    rotations: u64,
}

impl Default for ShapeCache {
    fn default() -> Self {
        Self::with_budget(SHAPE_CACHE_BUDGET_BYTES)
    }
}

pub(crate) fn paragraph_bytes(paragraph: &ShapedParagraph) -> usize {
    let runs: usize = paragraph
        .runs
        .iter()
        .map(|run| std::mem::size_of_val(run) + std::mem::size_of_val(run.glyphs.as_slice()))
        .sum();
    std::mem::size_of::<ShapedParagraph>()
        + std::mem::size_of_val(paragraph.clusters.as_slice())
        + runs
}

impl ShapeCache {
    pub(crate) fn with_budget(budget: usize) -> Self {
        Self {
            current: FastMap::default(),
            previous: FastMap::default(),
            current_bytes: 0,
            budget,
            hits: 0,
            misses: 0,
            rotations: 0,
        }
    }

    pub(crate) fn get(&mut self, key: &ParagraphKey) -> Option<Arc<ShapedParagraph>> {
        if let Some(found) = self.current.get(key) {
            self.hits += 1;
            return Some(Arc::clone(found));
        }
        let promoted = self.previous.remove(key)?;
        self.hits += 1;
        self.admit(*key, Arc::clone(&promoted));
        Some(promoted)
    }

    pub(crate) fn insert(&mut self, key: ParagraphKey, paragraph: Arc<ShapedParagraph>) {
        self.misses += 1;
        self.admit(key, paragraph);
    }

    fn admit(&mut self, key: ParagraphKey, paragraph: Arc<ShapedParagraph>) {
        let bytes = paragraph_bytes(&paragraph);
        if self.current_bytes + bytes > self.budget && !self.current.is_empty() {
            self.rotations += 1;
            self.previous = std::mem::take(&mut self.current);
            self.current_bytes = 0;
        }
        self.current_bytes += bytes;
        self.current.insert(key, paragraph);
    }

    pub(crate) fn clear(&mut self) {
        self.current = FastMap::default();
        self.previous = FastMap::default();
        self.current_bytes = 0;
    }

    pub(crate) fn stats(&self) -> ShapeCacheStats {
        ShapeCacheStats {
            hits: self.hits,
            misses: self.misses,
            entries: self.current.len() + self.previous.len(),
            bytes: self.current_bytes
                + self
                    .previous
                    .values()
                    .map(|paragraph| paragraph_bytes(paragraph))
                    .sum::<usize>(),
            rotations: self.rotations,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::paragraph_ranges;
    use crate::shape::SpanText;
    use crate::style::{FontWeight, StyledSpan, TextStyle};

    fn reference_feed(
        hasher: &mut FastHasher,
        context: &ShapeContext<'_>,
        display: &str,
        range: &Range<usize>,
        fonts_revision: u64,
    ) {
        hasher.write_u64(fonts_revision);
        hasher.write_u32(context.scale.to_bits());
        hasher
            .write_u8(u8::from(context.rounded_line_height) | u8::from(context.inline_cells) << 1);
        hasher.write_usize(range.start);
        display[range.clone()].hash(hasher);
        for (index, span) in context.spans.iter().enumerate() {
            let span_range = &context.span_ranges[index].range;
            let from = span_range.start.max(range.start);
            let to = span_range.end.min(range.end);
            let first_empty_span = range.is_empty() && span_range.end > range.start;
            if from >= to && !first_empty_span {
                continue;
            }
            hasher.write_usize(index);
            hasher.write_usize(from.saturating_sub(range.start));
            hasher.write_usize(to.saturating_sub(range.start));
            span.style.shaping_hash(hasher);
            span.inline_cell_width().map(f32::to_bits).hash(hasher);
            if first_empty_span {
                break;
            }
        }
    }

    fn reference_paragraph_key(
        context: &ShapeContext<'_>,
        display: &str,
        range: &Range<usize>,
        fonts_revision: u64,
    ) -> ParagraphKey {
        let mut first = FastHasher::default();
        let mut second = FastHasher::default();
        second.write_u64(SALT);
        for hasher in [&mut first, &mut second] {
            reference_feed(hasher, context, display, range, fonts_revision);
        }
        ParagraphKey(first.finish(), second.finish())
    }

    fn assert_keys_match_reference(spans: &[StyledSpan]) {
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
            scale: 1.5,
            rounded_line_height: true,
            inline_cells: true,
        };
        let mut span_cursor = 0;
        for range in paragraph_ranges(&display) {
            while span_cursor < span_ranges.len()
                && span_ranges[span_cursor].range.end <= range.start
            {
                span_cursor += 1;
            }
            let actual = paragraph_key(&context, &display, &range, span_cursor, 42);
            let expected = reference_paragraph_key(&context, &display, &range, 42);
            assert_eq!(actual, expected, "mismatch for paragraph range {range:?}");
        }
    }

    fn bold_style() -> TextStyle {
        TextStyle {
            weight: FontWeight::BOLD,
            line_height_px: 26.0,
            ..TextStyle::default()
        }
    }

    #[test]
    fn paragraph_key_matches_full_scan_for_multi_span_and_multi_paragraph_spans() {
        let regular = TextStyle::default();
        let bold = bold_style();
        let spans = vec![
            StyledSpan::new("fn ", bold.clone()),
            StyledSpan::new("main()", regular.clone()),
            StyledSpan::new(" {\n    let x = 1;\n    let y = ", bold.clone()),
            StyledSpan::new("2;\n", regular.clone()),
            StyledSpan::new("}", bold),
        ];
        assert_keys_match_reference(&spans);
    }

    #[test]
    fn paragraph_key_matches_full_scan_for_empty_paragraphs_and_trailing_newlines() {
        let regular = TextStyle::default();
        let bold = bold_style();
        for spans in [
            vec![StyledSpan::new("\n", regular.clone())],
            vec![
                StyledSpan::new("\n", bold.clone()),
                StyledSpan::new("\n", regular.clone()),
                StyledSpan::new("mid", bold.clone()),
                StyledSpan::new("\n\n", regular.clone()),
            ],
            vec![
                StyledSpan::new("line1", regular.clone()),
                StyledSpan::new("\n", bold.clone()),
            ],
            vec![
                StyledSpan::new("line1", regular.clone()),
                StyledSpan::new("\r", bold.clone()),
            ],
            vec![
                StyledSpan::new("line1", regular.clone()),
                StyledSpan::new("\r\n", bold),
            ],
        ] {
            assert_keys_match_reference(&spans);
        }
    }

    #[test]
    fn paragraph_key_matches_full_scan_for_zero_length_spans() {
        let regular = TextStyle::default();
        let bold = bold_style();
        for spans in [
            vec![],
            vec![StyledSpan::new("", regular.clone())],
            vec![
                StyledSpan::new("", bold.clone()),
                StyledSpan::new("ab", regular.clone()),
                StyledSpan::new("", bold.clone()),
                StyledSpan::new("cd\n", bold.clone()),
                StyledSpan::new("", regular.clone()),
                StyledSpan::new("ef", regular.clone()),
                StyledSpan::new("", bold.clone()),
            ],
            vec![
                StyledSpan::new("", bold.clone()),
                StyledSpan::new("\n", regular.clone()),
                StyledSpan::new("", bold),
                StyledSpan::new("", regular),
            ],
        ] {
            assert_keys_match_reference(&spans);
        }
    }

    #[test]
    fn paragraph_key_matches_full_scan_for_crlf_and_split_crlf_spans() {
        let regular = TextStyle::default();
        let bold = bold_style();
        let spans = vec![
            StyledSpan::new("first\r", regular.clone()),
            StyledSpan::new("\nsecond", bold.clone()),
            StyledSpan::new("\r", regular.clone()),
            StyledSpan::new("\n\r\n", bold.clone()),
            StyledSpan::new("last\r", regular),
            StyledSpan::new("\n", bold),
        ];
        assert_keys_match_reference(&spans);
    }
}
