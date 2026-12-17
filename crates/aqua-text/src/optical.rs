use skrifa::raw::types::Fixed;
use skrifa::raw::TableProvider;
use skrifa::MetadataProvider;

pub const OPSZ: skrifa::Tag = skrifa::Tag::new(b"opsz");

const POINTS_PER_PX: f32 = if cfg!(target_vendor = "apple") {
    1.0
} else {
    0.75
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OpticalSize {
    Independent,
    QuarterPoints(u16),
}

impl OpticalSize {
    #[must_use]
    pub fn at(size_px: f32) -> Self {
        let quarters = (size_px * POINTS_PER_PX * 4.0).round();
        Self::QuarterPoints(quarters.clamp(1.0, f32::from(u16::MAX)) as u16)
    }

    #[must_use]
    pub fn points(self) -> Option<f32> {
        match self {
            Self::Independent => None,
            Self::QuarterPoints(quarters) => Some(f32::from(quarters) / 4.0),
        }
    }
}

#[must_use]
pub fn varies_with_size(font: &skrifa::FontRef<'_>) -> bool {
    font.axes().get_by_tag(OPSZ).is_some() || font.trak().is_ok()
}

#[must_use]
pub fn tracking_at(sizes: &[f32], values: &[i16], points: f32) -> f32 {
    let table: Vec<(f32, f32)> = sizes
        .iter()
        .zip(values)
        .map(|(size, value)| (*size, f32::from(*value)))
        .collect();
    match table.iter().position(|(size, _)| points <= *size) {
        None => table.last().map_or(0.0, |(_, value)| *value),
        Some(0) => table[0].1,
        Some(index) => {
            let (low, low_value) = table[index - 1];
            let (high, high_value) = table[index];
            low_value + (high_value - low_value) * (points - low) / (high - low)
        }
    }
}

#[must_use]
pub fn tracking_em(font: &skrifa::FontRef<'_>, points: f32, units_per_em: f32) -> f32 {
    let Ok(trak) = font.trak() else {
        return 0.0;
    };
    let Some(Ok(horizontal)) = trak.horiz() else {
        return 0.0;
    };
    let data = trak.offset_data();
    let Ok(sizes) = horizontal.size_table(data) else {
        return 0.0;
    };
    let normal = horizontal
        .track_table()
        .iter()
        .find(|track| track.track() == Fixed::ZERO);
    let Some(Ok(values)) = normal.map(|track| track.per_size_values(data, horizontal.n_sizes()))
    else {
        return 0.0;
    };
    let sizes: Vec<f32> = sizes.iter().map(|size| size.get().to_f32()).collect();
    let values: Vec<i16> = values.iter().map(|value| value.get()).collect();
    tracking_at(&sizes, &values, points) / units_per_em
}
