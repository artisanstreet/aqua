use std::io::Cursor;

use aqua_media::decode::{decode_svg, MediaError, MAX_SVG_NODES};

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map_or(0, u32::from);
        let b2 = chunk.get(2).copied().map_or(0, u32::from);
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn png_bytes(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        width,
        height,
        image::Rgba(rgba),
    ))
    .write_to(&mut cursor, image::ImageFormat::Png)
    .expect("encode png");
    cursor.into_inner()
}

#[test]
fn rejects_external_href_and_xlink_href_file_reads() {
    let canary_path = std::env::temp_dir().join(format!(
        "aqua_svg_canary_{}_{}.png",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::write(&canary_path, png_bytes(4, 4, [255, 0, 0, 255])).expect("write canary png");
    let canary = canary_path.to_str().expect("utf-8 temp path");

    let cases = [
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="{canary}" width="4" height="4"/></svg>"#
        ),
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="4" height="4"><image xlink:href="{canary}" width="4" height="4"/></svg>"#
        ),
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="  {canary}  " width="4" height="4"/></svg>"#
        ),
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="https://example.com/a.png" width="4" height="4"/></svg>"#
            .to_string(),
    ];

    for probe_svg in &cases {
        let result = decode_svg(probe_svg.as_bytes(), 64 * 1024);
        assert!(
            matches!(result, Err(MediaError::Decode(_))),
            "expected Decode error for external href, got {result:?}"
        );
    }

    let _ = std::fs::remove_file(&canary_path);
}

#[test]
fn rejects_non_utf8_and_svgz_inputs() {
    // Gzip header (svgz) is not valid UTF-8 and must be rejected without decompressing.
    let fake_svgz = [0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xfe];
    assert!(matches!(
        decode_svg(&fake_svgz, 64 * 1024),
        Err(MediaError::Decode(_))
    ));
}

#[test]
fn rejects_excessive_xml_node_count() {
    let mut svg = String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4">"#);
    for _ in 0..=MAX_SVG_NODES {
        svg.push_str("<g/>");
    }
    svg.push_str("</svg>");
    assert!(matches!(
        decode_svg(svg.as_bytes(), 64 * 1024),
        Err(MediaError::OverBudget)
    ));
}

#[test]
fn rejects_oversized_embedded_data_images() {
    // A 256x256 uniform PNG compresses to a few hundred bytes, but decodes to 256 KiB of RGBA,
    // which exceeds the 16 KiB budget.
    let big_png = png_bytes(256, 256, [0, 255, 0, 255]);
    let encoded = encode_base64(&big_png);
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="data:image/png;base64,{encoded}" width="4" height="4"/></svg>"#
    );
    assert!(matches!(
        decode_svg(svg.as_bytes(), 16 * 1024),
        Err(MediaError::OverBudget)
    ));
}

#[test]
fn rejects_nested_data_svg_with_external_href() {
    let inner = r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="/etc/passwd" width="4" height="4"/></svg>"#;
    let encoded = encode_base64(inner.as_bytes());
    let outer = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="data:image/svg+xml;base64,{encoded}" width="4" height="4"/></svg>"#
    );
    assert!(matches!(
        decode_svg(outer.as_bytes(), 64 * 1024),
        Err(MediaError::Decode(_))
    ));
}

#[test]
fn decodes_benign_inline_svg_internal_refs_and_small_data_images() {
    let svg_with_refs = r##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">
        <defs>
            <linearGradient id="grad">
                <stop offset="0%" stop-color="#00ff00"/>
                <stop offset="100%" stop-color="#00ff00"/>
            </linearGradient>
            <rect id="box" width="8" height="8" fill="url(#grad)"/>
        </defs>
        <use href="#box"/>
    </svg>"##;
    let decoded = decode_svg(svg_with_refs.as_bytes(), 64 * 1024).expect("decode internal refs");
    assert_eq!((decoded.width(), decoded.height()), (16, 16));
    assert_eq!(decoded.pixel_at(8, 8), Some([0, 255, 0, 255]));

    let small_png = png_bytes(4, 4, [0, 0, 255, 255]);
    let encoded = encode_base64(&small_png);
    let svg_with_data = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="data:image/png;base64,{encoded}" width="4" height="4"/></svg>"#
    );
    let decoded = decode_svg(svg_with_data.as_bytes(), 64 * 1024).expect("decode small data image");
    assert_eq!((decoded.width(), decoded.height()), (8, 8));
    assert_eq!(decoded.pixel_at(4, 4), Some([0, 0, 255, 255]));

    let inner_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="#00ff00"/></svg>"##;
    let encoded_svg = encode_base64(inner_svg.as_bytes());
    let svg_with_embedded_svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="data:image/svg+xml;charset=utf-8;base64,{encoded_svg}" width="4" height="4"/></svg>"#
    );
    let decoded = decode_svg(svg_with_embedded_svg.as_bytes(), 64 * 1024)
        .expect("decode small single-level embedded svg");
    assert_eq!((decoded.width(), decoded.height()), (8, 8));
    assert_eq!(decoded.pixel_at(4, 4), Some([0, 255, 0, 255]));
}

#[test]
fn rejects_repeated_embedded_svgs_exceeding_cumulative_node_budget() {
    // 20 embedded SVGs with 6,000 <g/> nodes each => > 120,000 cumulative XML nodes (> MAX_SVG_NODES).
    let mut inner =
        String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4">"#);
    for _ in 0..6_000 {
        inner.push_str("<g/>");
    }
    inner.push_str("</svg>");
    let encoded = encode_base64(inner.as_bytes());

    let mut outer =
        String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4">"#);
    for _ in 0..20 {
        outer.push_str(&format!(
            r#"<image href="data:image/svg+xml;base64,{encoded}" width="4" height="4"/>"#
        ));
    }
    outer.push_str("</svg>");

    // Even with a large byte budget, cumulative XML nodes must be rejected.
    assert!(matches!(
        decode_svg(outer.as_bytes(), 64 * 1024 * 1024),
        Err(MediaError::OverBudget)
    ));
    assert!(matches!(
        decode_svg(outer.as_bytes(), 64 * 1024),
        Err(MediaError::OverBudget)
    ));
}

#[test]
fn rejects_repeated_embedded_svgs_exceeding_cumulative_byte_budget() {
    // Each embedded SVG is ~10 KiB with only a few XML nodes; 10 copies exceed a 64 KiB budget
    // while staying far below MAX_SVG_NODES and per-image max_embedded_bytes.
    let padding = "a".repeat(10 * 1024);
    let inner = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><!--{padding}--><rect width="4" height="4" fill="red"/></svg>"#
    );
    let encoded = encode_base64(inner.as_bytes());

    let mut outer =
        String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4">"#);
    for _ in 0..10 {
        outer.push_str(&format!(
            r#"<image href="data:image/svg+xml;base64,{encoded}" width="4" height="4"/>"#
        ));
    }
    outer.push_str("</svg>");

    assert!(matches!(
        decode_svg(outer.as_bytes(), 64 * 1024),
        Err(MediaError::OverBudget)
    ));
}

#[test]
fn rejects_deeply_nested_embedded_svg_chains() {
    let mut svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="#00ff00"/></svg>"##.to_string();
    for _ in 0..6 {
        let encoded = encode_base64(svg.as_bytes());
        svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="data:image/svg+xml;charset=utf-8;base64,{encoded}" width="4" height="4"/></svg>"#
        );
    }
    assert!(matches!(
        decode_svg(svg.as_bytes(), 64 * 1024),
        Err(MediaError::OverBudget)
    ));
}

#[test]
fn rejects_embedded_svgz_data_uri() {
    let fake_svgz = [0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xfe];
    let encoded = encode_base64(&fake_svgz);
    let outer = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="data:image/svg+xml;base64,{encoded}" width="4" height="4"/></svg>"#
    );
    assert!(matches!(
        decode_svg(outer.as_bytes(), 64 * 1024),
        Err(MediaError::Decode(_))
    ));
}
