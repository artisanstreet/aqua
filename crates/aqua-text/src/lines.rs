use std::ops::Range;
#[cfg(not(any(target_vendor = "apple", windows)))]
use std::sync::LazyLock;

#[cfg(not(any(target_vendor = "apple", windows)))]
use icu_segmenter::options::LineBreakOptions;
#[cfg(not(any(target_vendor = "apple", windows)))]
use icu_segmenter::{LineSegmenter, LineSegmenterBorrowed};
use unicode_bidi::{Level, ParagraphBidiInfo};

use crate::shape::{Cluster, ShapedParagraph};
use crate::style::{TextAlign, WrapMode};

const FIT_EPSILON: f32 = 0.001;

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn break_opportunities(text: &str, offset: usize) -> Vec<usize> {
    aqua_fonts_system::segment::line_breaks(text, offset)
}

#[cfg(not(any(target_vendor = "apple", windows)))]
static LINE_SEGMENTER: LazyLock<LineSegmenterBorrowed<'static>> =
    LazyLock::new(|| LineSegmenter::new_dictionary(LineBreakOptions::default()));

#[cfg(not(any(target_vendor = "apple", windows)))]
pub(crate) fn break_opportunities(text: &str, offset: usize) -> Vec<usize> {
    LINE_SEGMENTER
        .segment_str(text)
        .map(|position| position + offset)
        .collect()
}

fn tab_aware_width(cluster: &Cluster, x: f32) -> f32 {
    if cluster.tab && cluster.advance > 0.0 {
        let stops = (x / cluster.advance + FIT_EPSILON).floor() + 1.0;
        stops * cluster.advance - x
    } else {
        cluster.advance
    }
}

pub(crate) fn break_lines(
    clusters: &[Cluster],
    breaks: &[usize],
    wrap: WrapMode,
    limit: Option<f32>,
) -> Vec<Range<usize>> {
    let count = clusters.len();
    let Some(limit) = limit.filter(|_| wrap != WrapMode::None) else {
        return std::iter::once(0..count).collect();
    };
    let allowed_after = |index: usize| breaks.binary_search(&clusters[index].end()).is_ok();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut x = 0.0f32;
    let mut last_break: Option<usize> = None;
    let mut overflowed = false;
    let mut index = 0;
    while index < count {
        let cluster = &clusters[index];
        let width = tab_aware_width(cluster, x);
        let fits = x + width <= limit + FIT_EPSILON || cluster.blank;
        if !fits && index > start {
            match (wrap, last_break) {
                (WrapMode::Word | WrapMode::WordOrGlyph, Some(boundary)) => {
                    lines.push(start..boundary);
                    start = boundary;
                    index = boundary;
                    x = 0.0;
                    last_break = None;
                    overflowed = false;
                    continue;
                }
                (WrapMode::Word, None) => overflowed = true,
                _ => {
                    lines.push(start..index);
                    start = index;
                    x = 0.0;
                    last_break = None;
                    overflowed = false;
                    continue;
                }
            }
        }
        x += width;
        if index + 1 < count && allowed_after(index) {
            if overflowed {
                lines.push(start..index + 1);
                start = index + 1;
                x = 0.0;
                last_break = None;
                overflowed = false;
            } else {
                last_break = Some(index + 1);
            }
        }
        index += 1;
    }
    if start < count || lines.is_empty() {
        lines.push(start..count);
    }
    lines
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PlacedGlyph {
    pub cluster: usize,
    pub glyph: usize,
    pub x: f32,
    pub advance: f32,
    pub level: u8,
}

#[derive(Clone)]
pub(crate) struct PlacedLine {
    pub clusters: Range<usize>,
    pub glyphs: Vec<PlacedGlyph>,
    pub content_width: f32,
    pub rtl: bool,
    pub blank_count: usize,
    pub trailing_blanks: usize,
    pub last_in_paragraph: bool,
}

pub(crate) fn place_line(
    paragraph: &ShapedParagraph,
    range: Range<usize>,
    last_in_paragraph: bool,
) -> PlacedLine {
    let clusters = &paragraph.clusters[range.clone()];
    let count = clusters.len();
    let trailing = clusters.iter().rev().take_while(|c| c.blank).count();
    let content_end = count - trailing;
    let glyph_count: usize = clusters
        .iter()
        .map(|cluster| {
            if cluster.tab {
                1
            } else {
                cluster.glyphs().len()
            }
        })
        .sum();
    let mut glyphs = Vec::with_capacity(glyph_count);

    if !paragraph.base_rtl && clusters.iter().all(|c| c.level == 0) {
        let mut x = 0.0f32;
        let mut trailing_width = 0.0f32;
        let mut pen = 0.0f32;
        let mut blank_count = 0usize;
        for (position, cluster) in clusters.iter().enumerate() {
            let width = tab_aware_width(cluster, x);
            x += width;
            if position >= content_end {
                trailing_width += width;
            } else if cluster.blank {
                blank_count += 1;
            }
            let run = &paragraph.runs[cluster.run()];
            let indices = cluster.glyphs();
            if cluster.tab {
                glyphs.push(PlacedGlyph {
                    cluster: range.start + position,
                    glyph: indices.start,
                    x: pen,
                    advance: width,
                    level: 0,
                });
                pen += width;
                continue;
            }
            for glyph_index in indices {
                let glyph = &run.glyphs[glyph_index];
                glyphs.push(PlacedGlyph {
                    cluster: range.start + position,
                    glyph: glyph_index,
                    x: pen,
                    advance: glyph.advance,
                    level: 0,
                });
                pen += glyph.advance;
            }
        }
        let content_width = if last_in_paragraph {
            x
        } else {
            x - trailing_width
        };
        return PlacedLine {
            clusters: range,
            glyphs,
            content_width,
            rtl: false,
            blank_count,
            trailing_blanks: trailing,
            last_in_paragraph,
        };
    }

    let mut widths = Vec::with_capacity(count);
    let mut x = 0.0f32;
    for cluster in clusters {
        let width = tab_aware_width(cluster, x);
        widths.push(width);
        x += width;
    }
    let base_level = if paragraph.base_rtl {
        Level::rtl()
    } else {
        Level::ltr()
    };
    let bidi_levels: Vec<Level> = clusters
        .iter()
        .enumerate()
        .map(|(index, c)| {
            if index >= content_end {
                base_level
            } else {
                Level::new(c.level).unwrap_or_else(|_| Level::ltr())
            }
        })
        .collect();
    let order = ParagraphBidiInfo::reorder_visual(&bidi_levels);
    let trailing_width: f32 = widths[content_end..].iter().sum();
    let content_width = if last_in_paragraph {
        x
    } else {
        x - trailing_width
    };
    let mut pen = 0.0f32;
    for position in order {
        let cluster = &clusters[position];
        let width = widths[position];
        let level = bidi_levels[position].number();
        let run = &paragraph.runs[cluster.run()];
        let indices = cluster.glyphs();
        if cluster.tab {
            glyphs.push(PlacedGlyph {
                cluster: range.start + position,
                glyph: indices.start,
                x: pen,
                advance: width,
                level,
            });
            pen += width;
            continue;
        }
        for glyph_index in indices {
            let glyph = &run.glyphs[glyph_index];
            glyphs.push(PlacedGlyph {
                cluster: range.start + position,
                glyph: glyph_index,
                x: pen,
                advance: glyph.advance,
                level,
            });
            pen += glyph.advance;
        }
    }
    let blank_count = clusters[..content_end].iter().filter(|c| c.blank).count();
    PlacedLine {
        clusters: range,
        glyphs,
        content_width,
        rtl: paragraph.base_rtl,
        blank_count,
        trailing_blanks: trailing,
        last_in_paragraph,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    Left,
    Right,
    Center,
}

pub(crate) fn alignment_offset(line: &PlacedLine, align: TextAlign, container: f32) -> f32 {
    let side = match (align, line.rtl) {
        (TextAlign::Left, _) => Side::Left,
        (TextAlign::Right, _) => Side::Right,
        (TextAlign::Center, _) => Side::Center,
        (TextAlign::Start | TextAlign::Justify, false) | (TextAlign::End, true) => Side::Left,
        (TextAlign::Start | TextAlign::Justify, true) | (TextAlign::End, false) => Side::Right,
    };
    let free = (container - line.content_width).max(0.0);
    match side {
        Side::Left => 0.0,
        Side::Right => free,
        Side::Center => free / 2.0,
    }
}

pub(crate) fn can_justify(line: &PlacedLine, container: f32) -> bool {
    !line.last_in_paragraph && line.blank_count > 0 && line.content_width < container
}

pub(crate) fn justify(line: &mut PlacedLine, paragraph: &ShapedParagraph, container: f32) -> bool {
    if !can_justify(line, container) {
        return false;
    }
    let extra = (container - line.content_width) / line.blank_count as f32;
    let mut shift = 0.0f32;
    let mut content = 0.0f32;
    for placed in &mut line.glyphs {
        placed.x += shift;
        let cluster = &paragraph.clusters[placed.cluster];
        let last_glyph = placed.glyph + 1 == cluster.glyphs().end;
        let trailing_blank = placed.cluster >= line.clusters.end - line.trailing_blanks;
        if cluster.blank && last_glyph && !trailing_blank {
            placed.advance += extra;
            shift += extra;
        }
        content = content.max(placed.x + placed.advance);
    }
    line.content_width = content.max(container);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cluster(start: usize, advance: f32, blank: bool) -> Cluster {
        Cluster::new(start..start + 1, advance, 0, 0..1, 0, blank, false)
    }

    fn word_clusters(text: &str, width: f32) -> (Vec<Cluster>, Vec<usize>) {
        let clusters: Vec<_> = text
            .char_indices()
            .map(|(index, ch)| cluster(index, width, ch == ' '))
            .collect();
        (clusters, break_opportunities(text, 0))
    }

    #[test]
    fn word_wrap_breaks_after_spaces_and_hangs_blanks() {
        let (clusters, breaks) = word_clusters("aa bb cc", 10.0);
        let lines = break_lines(&clusters, &breaks, WrapMode::Word, Some(55.0));
        assert_eq!(lines, vec![0..6, 6..8]);
    }

    #[test]
    fn word_mode_never_splits_a_word() {
        let (clusters, breaks) = word_clusters("abcdefgh ij", 10.0);
        let lines = break_lines(&clusters, &breaks, WrapMode::Word, Some(30.0));
        assert_eq!(lines, vec![0..9, 9..11]);
    }

    #[test]
    fn word_or_glyph_splits_overlong_words_only() {
        let (clusters, breaks) = word_clusters("abcdefgh ij", 10.0);
        let lines = break_lines(&clusters, &breaks, WrapMode::WordOrGlyph, Some(30.0));
        assert_eq!(lines, vec![0..3, 3..6, 6..9, 9..11]);
    }

    #[test]
    fn glyph_mode_fills_every_line() {
        let (clusters, breaks) = word_clusters("ab cd ef", 10.0);
        let lines = break_lines(&clusters, &breaks, WrapMode::Glyph, Some(40.0));
        assert_eq!(lines, vec![0..4, 4..8]);
    }

    #[test]
    fn no_wrap_or_no_limit_is_one_line() {
        let (clusters, breaks) = word_clusters("ab cd ef", 10.0);
        assert_eq!(
            break_lines(&clusters, &breaks, WrapMode::None, Some(5.0)),
            vec![0..8]
        );
        assert_eq!(
            break_lines(&clusters, &breaks, WrapMode::Word, None),
            vec![0..8]
        );
    }

    #[test]
    fn tabs_advance_to_the_next_stop() {
        let mut tab = cluster(0, 80.0, false);
        tab.tab = true;
        assert_eq!(tab_aware_width(&tab, 0.0), 80.0);
        assert_eq!(tab_aware_width(&tab, 30.0), 50.0);
        assert_eq!(tab_aware_width(&tab, 80.0), 80.0);
    }

    fn test_paragraph(base_rtl: bool, specs: &[(f32, u8, bool, bool)]) -> ShapedParagraph {
        use crate::shape::{RunGlyph, ShapedRun};

        let mut glyphs = Vec::with_capacity(specs.len());
        let mut clusters = Vec::with_capacity(specs.len());
        for (i, &(advance, level, blank, tab)) in specs.iter().enumerate() {
            glyphs.push(RunGlyph {
                glyph_id: (i + 1) as u16,
                advance,
                x_offset: 0.0,
                y_offset: 0.0,
            });
            clusters.push(Cluster::new(
                i..i + 1,
                advance,
                0,
                i..i + 1,
                level,
                blank,
                tab,
            ));
        }
        ShapedParagraph {
            start: 0,
            end: specs.len(),
            base_rtl,
            clusters,
            runs: vec![ShapedRun {
                entry: None,
                size_px: 16.0,
                line_height: 20.0,
                cap_height: 11.0,
                glyphs,
            }],
            empty_line_height: 20.0,
            empty_ascent: 14.0,
            empty_descent: 4.0,
            empty_cap_height: 11.0,
            breaks: std::sync::OnceLock::new(),
        }
    }

    #[test]
    fn place_line_pure_ltr_handles_tabs_and_trailing_blanks() {
        let paragraph = test_paragraph(
            false,
            &[
                (10.0, 0, false, false),
                (40.0, 0, false, true),
                (10.0, 0, false, false),
                (5.0, 0, true, false),
                (5.0, 0, true, false),
            ],
        );

        let wrapped = place_line(&paragraph, 0..5, false);
        assert!(!wrapped.rtl);
        assert_eq!(wrapped.trailing_blanks, 2);
        assert_eq!(wrapped.blank_count, 0);
        assert_eq!(wrapped.content_width, 50.0);
        assert_eq!(wrapped.glyphs.len(), 5);
        assert_eq!(wrapped.glyphs.capacity(), 5);
        assert_eq!(wrapped.glyphs[1].x, 10.0);
        assert_eq!(wrapped.glyphs[1].advance, 30.0);
        assert_eq!(wrapped.glyphs[2].x, 40.0);
        assert!(wrapped.glyphs.iter().all(|g| g.level == 0));

        let last = place_line(&paragraph, 0..5, true);
        assert_eq!(last.content_width, 60.0);
    }

    #[test]
    fn place_line_pure_ltr_justify_preconditions_and_expansion() {
        let paragraph = test_paragraph(
            false,
            &[
                (10.0, 0, false, false),
                (5.0, 0, true, false),
                (15.0, 0, false, false),
                (5.0, 0, true, false),
            ],
        );

        let mut line = place_line(&paragraph, 0..4, false);
        assert_eq!(line.blank_count, 1);
        assert_eq!(line.trailing_blanks, 1);
        assert_eq!(line.content_width, 30.0);
        assert!(can_justify(&line, 50.0));
        assert!(!can_justify(&line, 30.0));
        assert!(justify(&mut line, &paragraph, 50.0));
        assert_eq!(line.glyphs[1].advance, 25.0);
        assert_eq!(line.glyphs[2].x, 35.0);
        assert_eq!(line.glyphs[3].advance, 5.0);
        assert_eq!(line.content_width, 55.0);

        let last = place_line(&paragraph, 0..4, true);
        assert!(!can_justify(&last, 50.0));
    }

    #[test]
    fn place_line_bidi_reorders_visual_order_and_resets_trailing_blanks() {
        let mixed = test_paragraph(
            false,
            &[
                (10.0, 0, false, false),
                (10.0, 1, false, false),
                (10.0, 1, false, false),
                (5.0, 1, true, false),
            ],
        );
        let placed = place_line(&mixed, 0..4, false);
        assert!(!placed.rtl);
        assert_eq!(placed.trailing_blanks, 1);
        assert_eq!(placed.content_width, 30.0);
        let order: Vec<usize> = placed.glyphs.iter().map(|g| g.cluster).collect();
        assert_eq!(order, vec![0, 2, 1, 3]);
        assert_eq!(placed.glyphs[3].level, 0);

        let rtl = test_paragraph(
            true,
            &[
                (10.0, 1, false, false),
                (10.0, 1, false, false),
                (5.0, 0, true, false),
            ],
        );
        let placed_rtl = place_line(&rtl, 0..3, false);
        assert!(placed_rtl.rtl);
        assert_eq!(placed_rtl.trailing_blanks, 1);
        assert_eq!(placed_rtl.content_width, 20.0);
        let rtl_order: Vec<usize> = placed_rtl.glyphs.iter().map(|g| g.cluster).collect();
        assert_eq!(rtl_order, vec![2, 1, 0]);
        assert_eq!(placed_rtl.glyphs[0].level, 1);
    }

    #[cfg(not(any(target_vendor = "apple", windows)))]
    #[test]
    fn cached_line_segmenter_matches_fresh_across_scripts_and_threads() {
        let samples = [
            ("The quick brown fox jumps over the lazy dog.", 0),
            ("Hello, world! (foo-bar); 'can't' [a/b] 3.14 — end.", 7),
            (
                "こんにちは世界、日本語の改行テスト。你好世界，中文换行测试。",
                13,
            ),
            ("ทุกสองสัปดาห์ภาษาไทยไม่มีช่องว่างระหว่างคำ", 21),
        ];

        let expected: Vec<Vec<usize>> = samples
            .iter()
            .map(|&(text, offset)| {
                let fresh = LineSegmenter::new_dictionary(LineBreakOptions::default());
                fresh.segment_str(text).map(|pos| pos + offset).collect()
            })
            .collect();

        for _ in 0..4 {
            for (&(text, offset), expected_breaks) in samples.iter().zip(&expected) {
                assert_eq!(&break_opportunities(text, offset), expected_breaks);
            }
        }

        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..8 {
                        for (&(text, offset), expected_breaks) in samples.iter().zip(&expected) {
                            assert_eq!(&break_opportunities(text, offset), expected_breaks);
                        }
                    }
                });
            }
        });
    }
}
