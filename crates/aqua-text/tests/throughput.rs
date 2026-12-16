use std::time::Instant;

use aqua_text::{FontManager, FontWeight, LineMode, StyledSpan, TextLayout, TextStyle, WrapMode};

const LINE: &str = "fn layout(&mut self, fonts: &mut FontManager) -> Arc<LaidOut> { let value = 42; // shaped text }";

#[test]
#[ignore]
fn shaping_and_wrapping_throughput() {
    let mut fonts = FontManager::new();
    let text = (0..2000)
        .map(|i| format!("{i}: {LINE}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut layout = TextLayout::new();
    layout.set_line_mode(LineMode::Multi);
    layout.set_wrap(WrapMode::WordOrGlyph);
    layout.set_text(&text, &TextStyle::default());
    layout.set_max_width(Some(600.0));
    let start = Instant::now();
    let first = layout.layout(&mut fonts);
    let cold = start.elapsed();
    layout.set_max_width(Some(500.0));
    let start = Instant::now();
    let second = layout.layout(&mut fonts);
    let rewrap = start.elapsed();
    println!(
        "throughput paragraphs=2000 cold_ms={:.1} rewrap_ms={:.1} lines_first={} lines_second={} reshapes={}",
        cold.as_secs_f64() * 1e3,
        rewrap.as_secs_f64() * 1e3,
        first.lines.len(),
        second.lines.len(),
        layout.reshape_count()
    );
}

#[test]
#[ignore]
fn startup_and_first_layout_cost() {
    let start = Instant::now();
    let mut fonts = FontManager::new();
    let discovery = start.elapsed();
    let mut layout = TextLayout::new();
    layout.set_text("Hello, Aqua", &TextStyle::default());
    let start = Instant::now();
    layout.layout(&mut fonts);
    let first = start.elapsed();
    let mut again = TextLayout::new();
    again.set_text("Hello, Aqua again", &TextStyle::default());
    let start = Instant::now();
    again.layout(&mut fonts);
    let second = start.elapsed();
    println!(
        "startup faces={} discovery_ms={:.1} first_layout_ms={:.2} second_layout_ms={:.3}",
        fonts.face_count(),
        discovery.as_secs_f64() * 1e3,
        first.as_secs_f64() * 1e3,
        second.as_secs_f64() * 1e3
    );
}

fn styled_multiline_spans(paragraphs: usize) -> Vec<StyledSpan> {
    let regular = TextStyle::default();
    let bold = TextStyle {
        weight: FontWeight::BOLD,
        ..TextStyle::default()
    };
    let large = TextStyle {
        size_px: 15.0,
        ..TextStyle::default()
    };
    let mut spans = Vec::with_capacity(paragraphs * 5);
    for i in 0..paragraphs {
        let suffix = if i + 1 < paragraphs { ";\n" } else { ";" };
        spans.push(StyledSpan::new("k", bold.clone()));
        spans.push(StyledSpan::new(format!("{i}"), regular.clone()));
        spans.push(StyledSpan::new("=", large.clone()));
        spans.push(StyledSpan::new("1", bold.clone()));
        spans.push(StyledSpan::new(suffix, regular.clone()));
    }
    spans
}

fn measure_styled_multiline(paragraphs: usize) -> (f64, f64, usize, u64, u64) {
    let mut fonts = FontManager::new();
    let spans = styled_multiline_spans(paragraphs);

    let mut cold_layout = TextLayout::new();
    cold_layout.set_line_mode(LineMode::Multi);
    cold_layout.set_wrap(WrapMode::WordOrGlyph);
    cold_layout.set_spans(spans.clone());
    cold_layout.set_max_width(Some(600.0));
    let start = Instant::now();
    let first = cold_layout.layout(&mut fonts);
    let cold_ms = start.elapsed().as_secs_f64() * 1e3;

    let before_warm = fonts.shape_cache_stats();
    let mut warm_layout = TextLayout::new();
    warm_layout.set_line_mode(LineMode::Multi);
    warm_layout.set_wrap(WrapMode::WordOrGlyph);
    warm_layout.set_spans(spans);
    warm_layout.set_max_width(Some(600.0));
    let start = Instant::now();
    let second = warm_layout.layout(&mut fonts);
    let warm_ms = start.elapsed().as_secs_f64() * 1e3;
    let after_warm = fonts.shape_cache_stats();

    assert_eq!(first.lines.len(), paragraphs);
    assert_eq!(second.lines.len(), paragraphs);
    (
        cold_ms,
        warm_ms,
        first.lines.len(),
        after_warm.hits - before_warm.hits,
        after_warm.misses - before_warm.misses,
    )
}

#[test]
#[ignore]
fn styled_multiline_shaping_throughput() {
    let (cold_500, warm_500, lines_500, hits_500, misses_500) = measure_styled_multiline(500);
    let (cold_2000, warm_2000, lines_2000, hits_2000, misses_2000) = measure_styled_multiline(2000);
    println!(
        "styled_multiline paragraphs=500 spans=2500 cold_ms={cold_500:.2} warm_ms={warm_500:.2} lines={lines_500} warm_hits={hits_500} warm_misses={misses_500}"
    );
    println!(
        "styled_multiline paragraphs=2000 spans=10000 cold_ms={cold_2000:.2} warm_ms={warm_2000:.2} lines={lines_2000} warm_hits={hits_2000} warm_misses={misses_2000}"
    );
    println!(
        "styled_multiline scaling_4x cold_ratio={:.2} warm_ratio={:.2}",
        cold_2000 / cold_500.max(0.001),
        warm_2000 / warm_500.max(0.001)
    );
}
