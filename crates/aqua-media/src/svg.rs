use std::sync::{
    atomic::{AtomicU64, AtomicU8, AtomicUsize, Ordering},
    Arc,
};

use resvg::usvg;

const REJECT_NONE: u8 = 0;
const REJECT_EXTERNAL: u8 = 1;
const REJECT_OVER_BUDGET: u8 = 2;
const REJECT_INVALID: u8 = 3;
const MAX_EMBEDDED_SVG_DEPTH: usize = 2;

struct DepthGuard<'a>(&'a AtomicUsize);

impl Drop for DepthGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct SvgLimits {
    pub max_source_bytes: usize,
    pub max_nodes: usize,
    pub max_embedded_bytes: usize,
    pub max_embedded_dim: u32,
    pub max_embedded_pixels: u64,
    pub max_embedded_decoded_bytes: u64,
    pub allow_embedded_images: bool,
}

#[derive(Debug)]
pub(crate) enum SvgError {
    TooLarge,
    Invalid(String),
    ExternalResource,
    EmbeddedImageOverBudget,
    EmbeddedImageInvalid,
}

fn record_rejection(slot: &AtomicU8, code: u8) {
    let _ = slot.compare_exchange(REJECT_NONE, code, Ordering::Relaxed, Ordering::Relaxed);
}

pub(crate) fn validate_xml<'a>(
    source: &'a str,
    limits: &SvgLimits,
) -> Result<(roxmltree::Document<'a>, usize), SvgError> {
    if source.len() > limits.max_source_bytes {
        return Err(SvgError::TooLarge);
    }
    let document =
        roxmltree::Document::parse(source).map_err(|error| SvgError::Invalid(error.to_string()))?;
    let node_count = document.descendants().count();
    if node_count > limits.max_nodes {
        return Err(SvgError::TooLarge);
    }
    if document
        .descendants()
        .flat_map(|node| node.attributes())
        .any(|attribute| {
            if attribute.name() != "href" {
                return false;
            }
            let value = attribute.value().trim();
            !value.starts_with('#')
                && !value
                    .get(..5)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
        })
    {
        return Err(SvgError::ExternalResource);
    }
    Ok((document, node_count))
}

pub(crate) fn parse_usvg_tree(
    source: &str,
    limits: &SvgLimits,
    outer_nodes: usize,
) -> Result<usvg::Tree, SvgError> {
    let rejected = Arc::new(AtomicU8::new(REJECT_NONE));
    let external = Arc::clone(&rejected);
    let embedded = Arc::clone(&rejected);
    let embedded_limits = *limits;
    let remaining = AtomicU64::new(limits.max_embedded_decoded_bytes);
    let remaining_nodes = AtomicUsize::new(limits.max_nodes.saturating_sub(outer_nodes));
    let svg_depth = AtomicUsize::new(0);
    let default_data = usvg::ImageHrefResolver::default_data_resolver();
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(move |_, _| {
                record_rejection(&external, REJECT_EXTERNAL);
                None
            }),
            resolve_data: Box::new(move |mime, data, options| {
                if !embedded_limits.allow_embedded_images {
                    record_rejection(&embedded, REJECT_EXTERNAL);
                    return None;
                }
                if data.len() > embedded_limits.max_embedded_bytes {
                    record_rejection(&embedded, REJECT_OVER_BUDGET);
                    return None;
                }
                let media_type = mime.split(';').next().unwrap_or("").trim();
                #[allow(deprecated)]
                let _depth_guard = if media_type.eq_ignore_ascii_case("image/svg+xml") {
                    if svg_depth
                        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |depth| {
                            (depth < MAX_EMBEDDED_SVG_DEPTH).then_some(depth + 1)
                        })
                        .is_err()
                    {
                        record_rejection(&embedded, REJECT_OVER_BUDGET);
                        return None;
                    }
                    let guard = DepthGuard(&svg_depth);
                    let Ok(nested) = std::str::from_utf8(data.as_slice()) else {
                        record_rejection(&embedded, REJECT_INVALID);
                        return None;
                    };
                    let svg_bytes = u64::try_from(data.len()).unwrap_or(u64::MAX);
                    if remaining
                        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |bytes| {
                            bytes.checked_sub(svg_bytes)
                        })
                        .is_err()
                    {
                        record_rejection(&embedded, REJECT_OVER_BUDGET);
                        return None;
                    }
                    let nested_nodes = match validate_xml(nested, &embedded_limits) {
                        Ok((_, nodes)) => nodes,
                        Err(SvgError::TooLarge) => {
                            record_rejection(&embedded, REJECT_OVER_BUDGET);
                            return None;
                        }
                        Err(SvgError::ExternalResource) => {
                            record_rejection(&embedded, REJECT_EXTERNAL);
                            return None;
                        }
                        Err(_) => {
                            record_rejection(&embedded, REJECT_INVALID);
                            return None;
                        }
                    };
                    if remaining_nodes
                        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |nodes| {
                            nodes.checked_sub(nested_nodes)
                        })
                        .is_err()
                    {
                        record_rejection(&embedded, REJECT_OVER_BUDGET);
                        return None;
                    }
                    Some(guard)
                } else {
                    let dimensions = embedded_dimensions(&data);
                    let Some((width, height)) = dimensions else {
                        record_rejection(&embedded, REJECT_INVALID);
                        return None;
                    };
                    let pixels = u64::from(width) * u64::from(height);
                    let decoded_bytes = pixels.saturating_mul(4);
                    if width == 0
                        || height == 0
                        || width > embedded_limits.max_embedded_dim
                        || height > embedded_limits.max_embedded_dim
                        || pixels > embedded_limits.max_embedded_pixels
                        || remaining
                            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |bytes| {
                                bytes.checked_sub(decoded_bytes)
                            })
                            .is_err()
                    {
                        record_rejection(&embedded, REJECT_OVER_BUDGET);
                        return None;
                    }
                    None
                };
                let result = default_data(mime, data, options);
                if result.is_none() {
                    record_rejection(&embedded, REJECT_INVALID);
                }
                result
            }),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(source, &options)
        .map_err(|error| SvgError::Invalid(error.to_string()))?;
    match rejected.load(Ordering::Relaxed) {
        REJECT_NONE => Ok(tree),
        REJECT_EXTERNAL => Err(SvgError::ExternalResource),
        REJECT_OVER_BUDGET => Err(SvgError::EmbeddedImageOverBudget),
        _ => Err(SvgError::EmbeddedImageInvalid),
    }
}

pub(crate) fn parse_tree(source: &str, limits: &SvgLimits) -> Result<usvg::Tree, SvgError> {
    let (_, outer_nodes) = validate_xml(source, limits)?;
    parse_usvg_tree(source, limits, outer_nodes)
}

fn embedded_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") && &bytes[12..16] == b"IHDR" {
        let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return Some((w, h));
    }
    if bytes.len() >= 10 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        let w = u32::from(u16::from_le_bytes(bytes[6..8].try_into().ok()?));
        let h = u32::from(u16::from_le_bytes(bytes[8..10].try_into().ok()?));
        return Some((w, h));
    }
    if bytes.len() >= 30 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        match &bytes[12..16] {
            b"VP8X" => {
                let w = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
                let h = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
                return Some((w, h));
            }
            b"VP8 " if bytes.len() >= 30 && &bytes[23..26] == b"\x9d\x01\x2a" => {
                let w = u32::from(u16::from_le_bytes(bytes[26..28].try_into().ok()?) & 0x3fff);
                let h = u32::from(u16::from_le_bytes(bytes[28..30].try_into().ok()?) & 0x3fff);
                return Some((w, h));
            }
            b"VP8L" if bytes.len() >= 25 && bytes[20] == 0x2f => {
                let bits = u32::from_le_bytes(bytes[21..25].try_into().ok()?);
                let w = 1 + (bits & 0x3fff);
                let h = 1 + ((bits >> 14) & 0x3fff);
                return Some((w, h));
            }
            _ => return None,
        }
    }
    if bytes.len() >= 4 && bytes[0] == 0xff && bytes[1] == 0xd8 {
        let mut i = 2;
        while i + 4 <= bytes.len() {
            while i < bytes.len() && bytes[i] != 0xff {
                i += 1;
            }
            while i < bytes.len() && bytes[i] == 0xff {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            let marker = bytes[i];
            i += 1;
            if matches!(marker, 0xd8 | 0xd9 | 0x01 | 0xd0..=0xd7) {
                continue;
            }
            if i + 2 > bytes.len() {
                break;
            }
            let len = usize::from(u16::from_be_bytes([bytes[i], bytes[i + 1]]));
            if len < 2 || i + len > bytes.len() {
                break;
            }
            if matches!(
                marker,
                0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf
            ) && len >= 7
            {
                let h = u32::from(u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]));
                let w = u32::from(u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]));
                return Some((w, h));
            }
            i += len;
        }
    }
    None
}
