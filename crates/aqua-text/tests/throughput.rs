use std::time::Instant;

use aqua_text::{
    FontFamily, FontManager, FontWeight, LineMode, StyledSpan, TextLayout, TextStyle, WrapMode,
};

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

fn mixed_script_corpus() -> Vec<String> {
    // 256 lines of distinct CJK, Hebrew, Greek, Cyrillic, math/box/geometric symbols, and emoji
    // that miss the primary Latin font and exercise fallback scanning.
    let mut chars: Vec<char> = Vec::new();
    for cp in 0x4E00u32..0x5400 {
        if let Some(ch) = char::from_u32(cp) {
            chars.push(ch);
        }
    }
    for cp in 0x05D0u32..=0x05EA {
        if let Some(ch) = char::from_u32(cp) {
            chars.push(ch);
        }
    }
    for cp in 0x2200u32..0x2280 {
        if let Some(ch) = char::from_u32(cp) {
            chars.push(ch);
        }
    }
    for cp in 0x2500u32..0x2580 {
        if let Some(ch) = char::from_u32(cp) {
            chars.push(ch);
        }
    }
    for cp in 0x1F600u32..0x1F630 {
        if let Some(ch) = char::from_u32(cp) {
            chars.push(ch);
        }
    }
    chars
        .chunks(16)
        .map(|chunk| chunk.iter().collect::<String>())
        .collect()
}

fn overflow_cjk_corpus() -> Vec<String> {
    // 9,000 distinct CJK characters (> SCAN_CACHE_LIMIT = 8,192) to force cache capacity transition.
    let chars: Vec<char> = (0x4E00u32..(0x4E00 + 9_000))
        .filter_map(char::from_u32)
        .collect();
    chars
        .chunks(32)
        .map(|chunk| chunk.iter().collect::<String>())
        .collect()
}

fn layout_signature(
    fonts: &mut FontManager,
    lines: &[String],
    style: &TextStyle,
) -> (Vec<f64>, u64) {
    let mut latencies_us = Vec::with_capacity(lines.len());
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for line in lines {
        let mut layout = TextLayout::new();
        layout.set_text(line, style);
        let start = Instant::now();
        let laid = layout.layout(fonts);
        latencies_us.push(start.elapsed().as_secs_f64() * 1e6);
        for glyph in &laid.lines[0].glyphs {
            hash ^= glyph.glyph_id as u64;
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    (latencies_us, hash)
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

#[test]
#[ignore]
fn multilingual_fallback_scan_throughput() {
    // Explicit Latin family stack (len >= 2) mirrors CSS font stacks where non-Latin scripts
    // miss named fallback candidates and resolve through FontManager::scan_for.
    let families = vec![
        FontFamily::Named("Liberation Sans".into()),
        FontFamily::Named("Liberation Serif".into()),
    ];
    let style = TextStyle {
        families: families.clone(),
        size_px: 16.0,
        ..TextStyle::default()
    };
    let mixed = mixed_script_corpus();

    // 1. Uncached fallback scans on mixed-script and symbol text (fresh FontManager).
    let mut fonts = FontManager::new();
    let total_start = Instant::now();
    let (mut cold_us, cold_hash) = layout_signature(&mut fonts, &mixed, &style);
    let cold_total_ms = total_start.elapsed().as_secs_f64() * 1e3;
    cold_us.sort_by(f64::total_cmp);

    // 2. Post-capacity lookups: warm a hot set, overflow SCAN_CACHE_LIMIT (8,192) while touching
    //    the hot set so generational promotion retains it, then measure re-querying the hot set.
    let hot_lines: Vec<String> = mixed.iter().take(16).cloned().collect();
    let overflow = overflow_cjk_corpus();
    let mut overflow_fonts = FontManager::new();
    let (_, _) = layout_signature(&mut overflow_fonts, &hot_lines, &style);
    let midpoint = overflow.len() / 2;
    let (_, _) = layout_signature(&mut overflow_fonts, &overflow[..midpoint], &style);
    // Re-access hot lines before crossing 8,192 so they are promoted to current generation.
    let (_, _) = layout_signature(&mut overflow_fonts, &hot_lines, &style);
    let (_, _) = layout_signature(&mut overflow_fonts, &overflow[midpoint..], &style);
    // Now measure post-capacity lookup latency on the hot lines (with a different size_px so
    // shape_cache misses and FontManager::scan_cache is exercised directly).
    let hot_style = TextStyle {
        families,
        size_px: 17.0,
        ..TextStyle::default()
    };
    let hot_start = Instant::now();
    let (mut post_cap_us, hot_hash) = layout_signature(&mut overflow_fonts, &hot_lines, &hot_style);
    let post_cap_total_ms = hot_start.elapsed().as_secs_f64() * 1e3;
    post_cap_us.sort_by(f64::total_cmp);

    println!(
        "multilingual_fallback faces={} cold_lines={} cold_total_ms={cold_total_ms:.2} cold_p50_us={:.1} cold_p95_us={:.1} cold_hash={cold_hash:#018x}",
        fonts.face_count(),
        mixed.len(),
        percentile(&cold_us, 0.50),
        percentile(&cold_us, 0.95),
    );
    println!(
        "post_capacity_hot hot_lines={} overflow_lines={} post_cap_total_ms={post_cap_total_ms:.2} post_cap_p50_us={:.1} post_cap_p95_us={:.1} hot_hash={hot_hash:#018x}",
        hot_lines.len(),
        overflow.len(),
        percentile(&post_cap_us, 0.50),
        percentile(&post_cap_us, 0.95),
    );
}
