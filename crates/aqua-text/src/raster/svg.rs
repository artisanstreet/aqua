use std::borrow::Cow;
use std::io::Read;

use aqua_core::Srgba8;
use flate2::read::GzDecoder;
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;
use roxmltree::{Document, ParsingOptions};
use skrifa::raw::{ReadError, TableProvider};
use skrifa::{FontRef, GlyphId, MetadataProvider};

use super::{Bitmap, FontEntry, RasterKey, SUBPIXEL_STEPS};

const DOCUMENT_BYTES: usize = 4 * 1024 * 1024;
const DOCUMENT_NODES: u32 = 65_536;
const MAX_DIMENSION: u32 = 4096;

#[derive(Debug, thiserror::Error)]
pub enum SvgGlyphError {
    #[error("cannot read the SVG table for glyph {glyph}")]
    Table {
        glyph: u16,
        #[source]
        source: ReadError,
    },
    #[error("cannot inflate the SVG document for glyph {glyph}")]
    Inflate {
        glyph: u16,
        #[source]
        source: std::io::Error,
    },
    #[error("the SVG document for glyph {glyph} exceeds {DOCUMENT_BYTES} bytes")]
    TooLarge { glyph: u16 },
    #[error("the SVG document for glyph {glyph} is not UTF-8")]
    Encoding {
        glyph: u16,
        #[source]
        source: std::str::Utf8Error,
    },
    #[error("the SVG document for glyph {glyph} is not XML")]
    Xml {
        glyph: u16,
        #[source]
        source: roxmltree::Error,
    },
    #[error("glyph {glyph} is not defined in the SVG document")]
    Missing { glyph: u16 },
    #[error("the SVG document for glyph {glyph} uses unsupported resources")]
    Unsupported { glyph: u16 },
    #[error("cannot draw the SVG document for glyph {glyph}")]
    Draw {
        glyph: u16,
        #[source]
        source: usvg::Error,
    },
    #[error("the bounds of SVG glyph {glyph} exceed the raster limit")]
    Bounds { glyph: u16 },
}

pub(super) fn document<'a>(
    font: &FontRef<'a>,
    glyph: GlyphId,
) -> Result<Option<&'a [u8]>, ReadError> {
    match font.svg() {
        Ok(table) => table.glyph_data(glyph),
        Err(ReadError::TableIsMissing(_)) => Ok(None),
        Err(source) => Err(source),
    }
}

fn decode(data: &[u8], glyph: u16) -> Result<Cow<'_, str>, SvgGlyphError> {
    if data.len() > DOCUMENT_BYTES {
        return Err(SvgGlyphError::TooLarge { glyph });
    }
    if !data.starts_with(&[0x1f, 0x8b]) {
        return std::str::from_utf8(data)
            .map(Cow::Borrowed)
            .map_err(|source| SvgGlyphError::Encoding { glyph, source });
    }
    let mut decoded = Vec::new();
    GzDecoder::new(data)
        .take(DOCUMENT_BYTES as u64 + 1)
        .read_to_end(&mut decoded)
        .map_err(|source| SvgGlyphError::Inflate { glyph, source })?;
    if decoded.len() > DOCUMENT_BYTES {
        return Err(SvgGlyphError::TooLarge { glyph });
    }
    String::from_utf8(decoded)
        .map(Cow::Owned)
        .map_err(|error| SvgGlyphError::Encoding {
            glyph,
            source: error.utf8_error(),
        })
}

fn css([r, g, b, a]: [u8; 4]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
}

fn resolve_colors(mut text: &str, font: &FontRef<'_>, key: &RasterKey) -> String {
    let palettes = font.color_palettes();
    let palette = palettes.get(key.palette_index(font));
    let mut resolved = String::with_capacity(text.len());
    while let Some((prefix, rest)) = text.split_once("var(") {
        resolved.push_str(prefix);
        let mut depth = 1usize;
        let Some(end) = rest.find(|c| {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            depth == 0
        }) else {
            resolved.push_str("var(");
            text = rest;
            break;
        };
        let value = &rest[..end];
        let (property, fallback) = value.split_once(',').unwrap_or((value, "black"));
        let color = property.trim().strip_prefix("--color").and_then(|index| {
            let Ok(index) = index.parse::<usize>() else {
                return None;
            };
            palette.as_ref()?.colors().get(index)
        });
        match color {
            Some(c) => resolved.push_str(&css([c.red, c.green, c.blue, c.alpha])),
            None => resolved.push_str(fallback.trim()),
        }
        text = &rest[end + 1..];
    }
    resolved.push_str(text);
    resolved
}

fn tree(text: &str, glyph: u16, em: f32, foreground: Srgba8) -> Result<usvg::Tree, SvgGlyphError> {
    let document = Document::parse_with_options(
        text,
        ParsingOptions {
            nodes_limit: DOCUMENT_NODES,
            ..ParsingOptions::default()
        },
    )
    .map_err(|source| SvgGlyphError::Xml { glyph, source })?;
    let root = document.root_element();
    let id = format!("glyph{glyph}");
    if root.tag_name().name() != "svg"
        || !root
            .descendants()
            .any(|node| node.attribute("id") == Some(id.as_str()))
    {
        return Err(SvgGlyphError::Missing { glyph });
    }
    if root.descendants().any(|node| {
        node.is_element()
            && (matches!(node.tag_name().name(), "image" | "script" | "foreignObject")
                || node
                    .attributes()
                    .any(|a| a.name() == "href" && !a.value().trim().starts_with('#')))
    }) {
        return Err(SvgGlyphError::Unsupported { glyph });
    }
    let first = root
        .first_child()
        .ok_or(SvgGlyphError::Missing { glyph })?
        .range()
        .start;
    let last = root
        .last_child()
        .ok_or(SvgGlyphError::Missing { glyph })?
        .range()
        .end;
    let opening = text[root.range().start..first]
        .strip_suffix('>')
        .ok_or(SvgGlyphError::Missing { glyph })?;
    let mut svg = String::from(opening);
    for attribute in ["width", "height"] {
        if !root.has_attribute(attribute) {
            svg.push_str(&format!(" {attribute}=\"{em}\""));
        }
    }
    if !root.has_attribute("color") {
        svg.push_str(&format!(" color=\"{}\"", css(foreground.0)));
    }
    svg.push('>');
    let content = &text[first..last];
    match root.attribute("id") == Some(&id) {
        true => svg.push_str(content),
        false => {
            svg.push_str("<defs>");
            svg.push_str(content);
            svg.push_str(&format!(
                "</defs><use xmlns:xlink=\"http://www.w3.org/1999/xlink\" xlink:href=\"#{id}\"/>"
            ));
        }
    }
    svg.push_str(&text[last..root.range().end]);
    let options = usvg::Options {
        default_size: usvg::Size::from_wh(em, em).expect("invariant: the em square is positive"),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..usvg::Options::default()
    };
    usvg::Tree::from_str(&svg, &options).map_err(|source| SvgGlyphError::Draw { glyph, source })
}

pub(super) fn rasterize(
    font: &FontRef<'_>,
    entry: &FontEntry,
    id: GlyphId,
    key: &RasterKey,
) -> Result<Option<Bitmap>, SvgGlyphError> {
    let glyph = key.glyph_id;
    let Some(data) = document(font, id).map_err(|source| SvgGlyphError::Table { glyph, source })?
    else {
        return Ok(None);
    };
    let text = decode(data, glyph)?;
    let resolved = resolve_colors(&text, font, key);
    let em = entry.units_per_em();
    let tree = tree(&resolved, glyph, em, key.foreground)?;
    if tree.root().children().is_empty() {
        return Err(SvgGlyphError::Missing { glyph });
    }
    let scale = key.size_px() / em;
    let shift = f32::from(key.subpixel) / f32::from(SUBPIXEL_STEPS);
    let bounds = tree.root().abs_layer_bounding_box();
    let left = (bounds.left() * scale + shift).floor() as i32;
    let right = (bounds.right() * scale + shift).ceil() as i32;
    let top = (bounds.top() * scale).floor() as i32;
    let bottom = (bounds.bottom() * scale).ceil() as i32;
    let width = left.abs_diff(right);
    let height = top.abs_diff(bottom);
    if width > MAX_DIMENSION || height > MAX_DIMENSION || top == i32::MIN {
        return Err(SvgGlyphError::Bounds { glyph });
    }
    let mut pixmap = Pixmap::new(width, height).ok_or(SvgGlyphError::Bounds { glyph })?;
    let transform = Transform::from_row(scale, 0.0, 0.0, scale, shift - left as f32, -(top as f32));
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Ok(Some(Bitmap {
        left,
        top: -top,
        width,
        height,
        data: pixmap.take(),
    }))
}
