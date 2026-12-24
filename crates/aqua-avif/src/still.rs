use oxideav_heif::props::{Colr, ItemProperties};
use oxideav_heif::HeifFile;

use crate::{color, decoder, extent, parse, AvifError, Cicp, Color, Rgba};

pub(crate) fn declared(colors: &[&Colr]) -> Option<Color> {
    let icc = colors.iter().find_map(|color| match color {
        Colr::Icc { profile, .. } => Some(Color::Icc(profile.clone())),
        _ => None,
    });
    let coded = colors.iter().find_map(|color| match color {
        Colr::Nclx {
            primaries,
            transfer,
            ..
        } => Some(Color::Coded(Cicp {
            primaries: *primaries,
            transfer: *transfer,
        })),
        _ => None,
    });
    icc.or(coded)
}

fn container_color(bytes: &[u8]) -> Result<Option<Color>, AvifError> {
    let container = |error: oxideav_heif::HeifError| AvifError::Container(error.to_string());
    let file = HeifFile::parse_borrowed(bytes).map_err(container)?;
    let meta = file.meta().map_err(container)?;
    let primary = meta
        .primary_item()
        .ok_or(AvifError::Container("missing primary item".into()))?;
    let properties = ItemProperties::resolve(meta, primary.id).map_err(container)?;
    Ok(declared(&properties.colrs()))
}

pub fn decode(bytes: &[u8], max_pixels: u64) -> Result<Rgba, AvifError> {
    let avif = parse(bytes)?;
    extent(&avif, max_pixels)?;
    let declared = container_color(bytes)?;
    let mut image = decoder::with_picture(&avif.primary_item, max_pixels, |picture| {
        color::rgba(picture, declared)
    })??;
    if let Some(alpha) = &avif.alpha_item {
        let premultiplied = avif.premultiplied_alpha;
        decoder::with_picture(alpha, max_pixels, |picture| {
            color::apply_alpha(&mut image, picture, premultiplied)
        })??;
    }
    Ok(image)
}
