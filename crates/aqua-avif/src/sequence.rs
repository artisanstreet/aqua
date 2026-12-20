use std::time::Duration;

use oxideav_heif::{
    sequence::{parse_movie, sample_bytes},
    HeifFile,
};

use crate::{color, decoder, AvifError, Rgba};

fn container(error: impl std::fmt::Display) -> AvifError {
    AvifError::Container(error.to_string())
}

pub fn sequence(
    bytes: impl AsRef<[u8]>,
    max_pixels: u64,
    max_frames: usize,
) -> Result<impl Iterator<Item = Result<(Rgba, Duration), AvifError>>, AvifError> {
    if max_pixels == 0 {
        return Err(AvifError::TooManyPixels(0));
    }
    let file = HeifFile::from_data(bytes).map_err(container)?;
    let movie = parse_movie(&file)
        .map_err(container)?
        .ok_or(AvifError::Unsupported("missing sequence"))?;
    let track = movie
        .visual_tracks()
        .find(|t| {
            matches!(&t.handler, b"pict" | b"vide")
                && t.primary_entry().is_some_and(|e| e.entry_type == *b"av01")
        })
        .ok_or(AvifError::Unsupported("missing AV1 picture track"))?;
    if track.samples.len() > max_frames {
        return Err(AvifError::Unsupported("too many sequence frames"));
    }
    let scale = track.timescale;
    if scale == 0 {
        return Err(AvifError::Unsupported("zero track timescale"));
    }
    let declared = track
        .primary_entry()
        .and_then(|entry| crate::declared(&entry.colr.iter().collect::<Vec<_>>()));
    let mut decoder = decoder::open(max_pixels)?;
    let mut alpha = movie
        .alpha_track_of(track.track_id)
        .map(|aux| {
            if aux.samples.len() != track.samples.len() {
                return Err(AvifError::Unsupported("unmatched alpha samples"));
            }
            let premultiplied = track.references_of(b"prem").contains(&aux.track_id);
            Ok((
                decoder::open(max_pixels)?,
                aux.samples.clone(),
                premultiplied,
            ))
        })
        .transpose()?;
    let samples = track.samples.clone();
    Ok(samples.into_iter().enumerate().map(move |(index, sample)| {
        let data = sample_bytes(&file, &sample).map_err(container)?;
        let mut image = decoder.read(data, |picture| color::rgba(picture, declared.clone()))??;
        if let Some((decoder, samples, premultiplied)) = &mut alpha {
            let data = sample_bytes(&file, &samples[index]).map_err(container)?;
            decoder.read(data, |picture| {
                color::apply_alpha(&mut image, picture, *premultiplied)
            })??;
        }
        let delay =
            Duration::from_nanos(u64::from(sample.duration) * 1_000_000_000 / u64::from(scale));
        Ok((image, delay))
    }))
}
