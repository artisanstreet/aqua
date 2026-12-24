use super::{caret_x_in_line, selection_span, CaretRect, LaidGlyph, LaidOut, Rect, TextLayout};
use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

struct Entry<'a> {
    line: usize,
    glyph: &'a LaidGlyph,
    covered_end: usize,
}

struct Edge {
    byte: usize,
    order: usize,
    x: f32,
}

struct Edges(Vec<Edge>);

impl Edges {
    fn new(line: &super::LaidLine, text: &str) -> Self {
        let mut edges = super::glyph_edges(line, text)
            .into_iter()
            .enumerate()
            .map(|(order, (x, byte))| Edge { byte, order, x })
            .collect::<Vec<_>>();
        edges.sort_by_key(|edge| edge.byte);
        edges.dedup_by_key(|edge| edge.byte);
        Self(edges)
    }

    fn nearest(&self, byte: usize) -> Option<f32> {
        let index = self.0.partition_point(|edge| edge.byte < byte);
        self.0[index.saturating_sub(1)..self.0.len().min(index + 1)]
            .iter()
            .min_by_key(|edge| (byte.abs_diff(edge.byte), edge.order))
            .map(|edge| edge.x)
    }
}

fn visual_line_index(lines: &[super::LaidLine]) -> Vec<(usize, usize)> {
    if lines
        .windows(2)
        .all(|pair| pair[0].display_range.end <= pair[1].display_range.start)
    {
        return lines
            .iter()
            .enumerate()
            .map(|(i, line)| (line.display_range.start, i))
            .collect();
    }
    let mut events = Vec::with_capacity(lines.len() * 2);
    for (i, line) in lines.iter().enumerate() {
        events.push((line.display_range.start, i));
        events.push((line.display_range.end + 1, i));
    }
    events.sort_unstable();
    let mut active = BTreeSet::new();
    let mut latest = 0;
    let mut index = Vec::with_capacity(events.len());
    for (byte, i) in events {
        if lines[i].display_range.start == byte {
            active.insert(i);
            latest = latest.max(i);
        } else {
            active.remove(&i);
        }
        index.push((byte, active.last().copied().unwrap_or(latest)));
    }
    index
}

pub struct TextGeometry<'a> {
    layout: &'a TextLayout,
    laid: &'a LaidOut,
    boundaries: Vec<usize>,
    glyphs: Vec<Entry<'a>>,
    lines: Vec<(usize, usize)>,
    edges: Vec<OnceCell<Edges>>,
}

impl TextLayout {
    pub fn indexed_geometry(&self) -> Option<TextGeometry<'_>> {
        let laid = self.cached.as_deref()?;
        let mut glyphs = Vec::with_capacity(laid.lines.iter().map(|line| line.glyphs.len()).sum());
        for (line, row) in laid.lines.iter().enumerate() {
            glyphs.extend(row.glyphs.iter().map(|glyph| Entry {
                line,
                glyph,
                covered_end: glyph.display_byte_end,
            }));
        }
        glyphs.sort_by_key(|entry| entry.glyph.display_byte_start);
        let mut end = 0;
        for entry in &mut glyphs {
            end = end.max(entry.glyph.display_byte_end);
            entry.covered_end = end;
        }
        let boundaries = self
            .display_text
            .grapheme_indices(true)
            .map(|(offset, _)| offset)
            .chain(std::iter::once(self.display_text.len()))
            .collect();
        Some(TextGeometry {
            layout: self,
            laid,
            boundaries,
            glyphs,
            lines: visual_line_index(&laid.lines),
            edges: laid.lines.iter().map(|_| OnceCell::new()).collect(),
        })
    }
}

impl TextGeometry<'_> {
    fn boundary(&self, source: usize) -> usize {
        let byte = self.layout.to_display(source);
        let after = self.boundaries.partition_point(|offset| *offset <= byte);
        self.boundaries[after - 1]
    }

    pub fn caret(&self, source: usize) -> Option<CaretRect> {
        let byte = self.layout.to_display(source);
        let after = self.lines.partition_point(|(start, _)| *start <= byte);
        let index = match after {
            0 => 0,
            count => self.lines[count - 1].1,
        };
        let line = self.laid.lines.get(index)?;
        let first = self
            .glyphs
            .partition_point(|entry| entry.glyph.display_byte_start < byte);
        let glyph = self.glyphs[first..]
            .iter()
            .take_while(|entry| entry.glyph.display_byte_start == byte)
            .find(|entry| entry.line == index)
            .map(|entry| entry.glyph);
        let x = match glyph {
            Some(glyph) if glyph.bidi_level % 2 == 1 => glyph.x + glyph.w,
            Some(glyph) => glyph.x,
            None if line.display_range.start < byte
                && byte < line.display_range.end
                && !line.glyphs.is_empty() =>
            {
                self.edges[index]
                    .get_or_init(|| Edges::new(line, &self.layout.display_text))
                    .nearest(byte)?
            }
            None => caret_x_in_line(
                line,
                byte,
                self.laid.constrained_width,
                &self.layout.display_text,
            ),
        };
        Some(CaretRect {
            x,
            y_top: line.y_top,
            height: line.height,
        })
    }

    pub fn first_rect(&self, range: Range<usize>) -> Option<Rect> {
        let a = self.boundary(range.start);
        let b = self.boundary(range.end);
        let (start, end) = (a.min(b), a.max(b));
        if start == end {
            return None;
        }
        let first = self
            .glyphs
            .partition_point(|entry| entry.covered_end <= start);
        let entry = self.glyphs.get(first)?;
        if self
            .glyphs
            .get(first + 1)
            .is_some_and(|next| next.glyph.display_byte_start < end)
        {
            return self.selection_rects(range).into_iter().next();
        }
        let (left, right) = selection_span(&self.layout.display_text, entry.glyph, start, end)?;
        let line = &self.laid.lines[entry.line];
        Some(Rect {
            x: left,
            y: line.y_top,
            w: right - left,
            h: line.height,
        })
    }

    pub fn selection_rects(&self, range: Range<usize>) -> Vec<Rect> {
        let a = self.boundary(range.start);
        let b = self.boundary(range.end);
        let (start, end) = (a.min(b), a.max(b));
        if start == end {
            return Vec::new();
        }
        let first = self
            .glyphs
            .partition_point(|entry| entry.covered_end <= start);
        let mut spans = self.glyphs[first..]
            .iter()
            .take_while(|entry| entry.glyph.display_byte_start < end)
            .filter_map(|entry| {
                selection_span(&self.layout.display_text, entry.glyph, start, end)
                    .map(|(left, right)| (entry.line, left, right))
            })
            .collect::<Vec<_>>();
        spans.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
        let mut out = Vec::new();
        for group in spans.chunk_by(|a, b| a.0 == b.0) {
            let line = &self.laid.lines[group[0].0];
            super::append_rects(
                &mut out,
                line,
                group.iter().map(|&(_, left, right)| (left, right)),
            );
        }
        out
    }
}
