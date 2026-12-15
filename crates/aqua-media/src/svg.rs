use std::io::Cursor;
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc,
};

use resvg::usvg;

const REJECT_NONE: u8 = 0;
const REJECT_EXTERNAL: u8 = 1;
const REJECT_OVER_BUDGET: u8 = 2;
const REJECT_INVALID: u8 = 3;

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
) -> Result<roxmltree::Document<'a>, SvgError> {
    if source.len() > limits.max_source_bytes {
        return Err(SvgError::TooLarge);
    }
    let document =
        roxmltree::Document::parse(source).map_err(|error| SvgError::Invalid(error.to_string()))?;
    if document.descendants().count() > limits.max_nodes {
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
    Ok(document)
}

pub(crate) fn parse_usvg_tree(source: &str, limits: &SvgLimits) -> Result<usvg::Tree, SvgError> {
    let rejected = Arc::new(AtomicU8::new(REJECT_NONE));
    let external = Arc::clone(&rejected);
    let embedded = Arc::clone(&rejected);
    let embedded_limits = *limits;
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
                if media_type.eq_ignore_ascii_case("image/svg+xml") {
                    let Ok(nested) = std::str::from_utf8(data.as_slice()) else {
                        record_rejection(&embedded, REJECT_INVALID);
                        return None;
                    };
                    match validate_xml(nested, &embedded_limits) {
                        Ok(_) => {}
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
                    }
                } else {
                    let dimensions = image::ImageReader::new(Cursor::new(data.as_slice()))
                        .with_guessed_format()
                        .ok()
                        .and_then(|reader| reader.into_dimensions().ok());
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
                        || decoded_bytes > embedded_limits.max_embedded_decoded_bytes
                    {
                        record_rejection(&embedded, REJECT_OVER_BUDGET);
                        return None;
                    }
                }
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
    validate_xml(source, limits)?;
    parse_usvg_tree(source, limits)
}
