use std::sync::{Arc, OnceLock};

use image::{DynamicImage, ImageBuffer, Rgba};
use moxcms::{
    CicpColorPrimaries, CicpProfile, ColorProfile, DataColorSpace, Layout, MatrixCoefficients,
    TransferCharacteristics, Transform16BitExecutor, Transform8BitExecutor, TransformOptions,
};

use super::MediaError;

const SDR_WHITE_NITS: f64 = 203.0;
const PQ_PEAK_NITS: f64 = 10_000.0;
const HLG_PEAK_NITS: f64 = 1_000.0;
const TONE_KNEE: f64 = 0.8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ColorSpace {
    #[default]
    Srgb,
    DisplayP3,
}

impl ColorSpace {
    fn profile(self) -> ColorProfile {
        match self {
            Self::Srgb => ColorProfile::new_srgb(),
            Self::DisplayP3 => ColorProfile::new_display_p3(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Range {
    Pq,
    Hlg,
}

#[derive(Clone, Debug)]
pub(crate) enum SourceColor {
    Srgb,
    Rgb(Arc<ColorProfile>),
    Gray(Arc<ColorProfile>),
    HighDynamic {
        primaries: CicpColorPrimaries,
        range: Range,
    },
}

fn transformable(profile: &ColorProfile, layout: Layout) -> bool {
    profile
        .create_transform_8bit(
            layout,
            &ColorProfile::new_srgb(),
            Layout::Rgba,
            TransformOptions::default(),
        )
        .is_ok()
}

fn coded_primaries(code: u16) -> CicpColorPrimaries {
    match u8::try_from(code).map(CicpColorPrimaries::try_from) {
        Ok(Ok(CicpColorPrimaries::Unspecified | CicpColorPrimaries::Reserved) | Err(_))
        | Err(_) => CicpColorPrimaries::Bt709,
        Ok(Ok(primaries)) => primaries,
    }
}

fn coded_transfer(code: u16) -> TransferCharacteristics {
    match u8::try_from(code).map(TransferCharacteristics::try_from) {
        Ok(
            Ok(TransferCharacteristics::Unspecified | TransferCharacteristics::Reserved) | Err(_),
        )
        | Err(_) => TransferCharacteristics::Srgb,
        Ok(Ok(transfer)) => transfer,
    }
}

fn cicp(primaries: CicpColorPrimaries, transfer: TransferCharacteristics) -> ColorProfile {
    ColorProfile::new_from_cicp(CicpProfile {
        color_primaries: primaries,
        transfer_characteristics: transfer,
        matrix_coefficients: MatrixCoefficients::Bt709,
        full_range: true,
    })
}

impl SourceColor {
    pub fn icc(bytes: &[u8]) -> Self {
        match ColorProfile::new_from_slice(bytes) {
            Ok(profile)
                if profile.color_space == DataColorSpace::Rgb
                    && transformable(&profile, Layout::Rgba) =>
            {
                Self::Rgb(Arc::new(profile))
            }
            Ok(profile)
                if profile.color_space == DataColorSpace::Gray
                    && transformable(&profile, Layout::GrayAlpha) =>
            {
                Self::Gray(Arc::new(profile))
            }
            Ok(_) | Err(_) => Self::Srgb,
        }
    }

    pub fn coded(primaries: u16, transfer: u16) -> Self {
        let primaries = coded_primaries(primaries);
        match (primaries, coded_transfer(transfer)) {
            (CicpColorPrimaries::Bt709, TransferCharacteristics::Srgb) => Self::Srgb,
            (primaries, TransferCharacteristics::Smpte2084) => Self::HighDynamic {
                primaries,
                range: Range::Pq,
            },
            (primaries, TransferCharacteristics::Hlg) => Self::HighDynamic {
                primaries,
                range: Range::Hlg,
            },
            (primaries, transfer) => {
                let profile = cicp(primaries, transfer);
                match profile.is_matrix_shaper() && transformable(&profile, Layout::Rgba) {
                    true => Self::Rgb(Arc::new(profile)),
                    false => Self::Srgb,
                }
            }
        }
    }
}

fn pq_to_display(encoded: f64) -> f64 {
    let power = encoded.max(0.0).powf(1.0 / 78.843_75);
    let numerator = (power - 0.835_937_5).max(0.0);
    let denominator = 18.851_562_5 - 18.6875 * power;
    (numerator / denominator).powf(1.0 / 0.159_301_757_812_5) * PQ_PEAK_NITS
}

fn hlg_to_display(encoded: f64) -> f64 {
    let (a, b, c) = (0.178_832_77, 0.284_668_92, 0.559_910_73);
    let scene = match encoded <= 0.5 {
        true => encoded * encoded / 3.0,
        false => (((encoded - c) / a).exp() + b) / 12.0,
    };
    scene.max(0.0).powf(1.2) * HLG_PEAK_NITS
}

fn tone_map(nits: f64) -> f64 {
    let relative = nits / SDR_WHITE_NITS;
    let excess = relative - TONE_KNEE;
    match excess <= 0.0 {
        true => relative.max(0.0),
        false => TONE_KNEE + excess / (1.0 + excess / (1.0 - TONE_KNEE)),
    }
}

fn tone_curve(range: Range) -> Vec<u16> {
    (0..=u16::MAX)
        .map(|sample| {
            let encoded = f64::from(sample) / 65535.0;
            let nits = match range {
                Range::Pq => pq_to_display(encoded),
                Range::Hlg => hlg_to_display(encoded),
            };
            (tone_map(nits) * 65535.0).round() as u16
        })
        .collect()
}

enum Plan {
    Identity,
    Rgb(Arc<ColorProfile>),
    Gray(Arc<ColorProfile>),
    Tone {
        profile: Arc<ColorProfile>,
        curve: Vec<u16>,
    },
}

pub(crate) struct Conversion {
    space: ColorSpace,
    plan: Plan,
    narrow: OnceLock<Result<Arc<Transform8BitExecutor>, String>>,
    wide: OnceLock<Result<Arc<Transform16BitExecutor>, String>>,
}

type Rgba16 = ImageBuffer<Rgba<u16>, Vec<u16>>;

fn failed(error: &str) -> MediaError {
    MediaError::Decode(format!("convert colour profile: {error}"))
}

impl Conversion {
    pub fn new(source: &SourceColor, space: ColorSpace) -> Self {
        let plan = match (source, space) {
            (SourceColor::Srgb, ColorSpace::Srgb) => Plan::Identity,
            (SourceColor::Srgb, _) => Plan::Rgb(Arc::new(ColorProfile::new_srgb())),
            (SourceColor::Rgb(profile), _) => Plan::Rgb(Arc::clone(profile)),
            (SourceColor::Gray(profile), _) => Plan::Gray(Arc::clone(profile)),
            (SourceColor::HighDynamic { primaries, range }, _) => Plan::Tone {
                profile: Arc::new(cicp(*primaries, TransferCharacteristics::Linear)),
                curve: tone_curve(*range),
            },
        };
        Self {
            space,
            plan,
            narrow: OnceLock::new(),
            wide: OnceLock::new(),
        }
    }

    pub fn space(&self) -> ColorSpace {
        self.space
    }

    fn layout(&self, gray: bool) -> Layout {
        match (&self.plan, gray) {
            (Plan::Gray(_), true) => Layout::GrayAlpha,
            _ => Layout::Rgba,
        }
    }

    fn profile(&self) -> Option<&ColorProfile> {
        match &self.plan {
            Plan::Identity => None,
            Plan::Rgb(profile) | Plan::Gray(profile) | Plan::Tone { profile, .. } => Some(profile),
        }
    }

    fn narrow(&self, layout: Layout) -> Result<&Arc<Transform8BitExecutor>, MediaError> {
        let profile = self
            .profile()
            .expect("invariant: identity plans never transform");
        self.narrow
            .get_or_init(|| {
                profile
                    .create_transform_8bit(
                        layout,
                        &self.space.profile(),
                        Layout::Rgba,
                        TransformOptions::default(),
                    )
                    .map_err(|error| error.to_string())
            })
            .as_ref()
            .map_err(|error| failed(error))
    }

    fn wide(&self, layout: Layout) -> Result<&Arc<Transform16BitExecutor>, MediaError> {
        let profile = self
            .profile()
            .expect("invariant: identity plans never transform");
        self.wide
            .get_or_init(|| {
                profile
                    .create_transform_16bit(
                        layout,
                        &self.space.profile(),
                        Layout::Rgba,
                        TransformOptions::default(),
                    )
                    .map_err(|error| error.to_string())
            })
            .as_ref()
            .map_err(|error| failed(error))
    }

    fn gray_source(&self, image: &DynamicImage) -> bool {
        matches!(self.plan, Plan::Gray(_))
            && matches!(
                image,
                DynamicImage::ImageLuma8(_)
                    | DynamicImage::ImageLumaA8(_)
                    | DynamicImage::ImageLuma16(_)
                    | DynamicImage::ImageLumaA16(_)
            )
    }

    fn wide_source(image: &DynamicImage) -> bool {
        !matches!(
            image,
            DynamicImage::ImageLuma8(_)
                | DynamicImage::ImageLumaA8(_)
                | DynamicImage::ImageRgb8(_)
                | DynamicImage::ImageRgba8(_)
        )
    }

    pub fn apply(&self, image: DynamicImage) -> Result<DynamicImage, MediaError> {
        let gray = self.gray_source(&image);
        match &self.plan {
            Plan::Identity => Ok(image),
            Plan::Gray(_) if !gray => Ok(image),
            Plan::Tone { curve, .. } => {
                let mut wide = image.into_rgba16();
                for pixel in wide.pixels_mut() {
                    for channel in &mut pixel.0[..3] {
                        *channel = curve[usize::from(*channel)];
                    }
                }
                self.wide_rgba(&wide).map(DynamicImage::ImageRgba16)
            }
            Plan::Rgb(_) | Plan::Gray(_) => {
                let (width, height) = (image.width(), image.height());
                match (Self::wide_source(&image), gray) {
                    (false, false) => {
                        let source = image.into_rgba8();
                        let mut target = vec![0u8; source.as_raw().len()];
                        self.narrow(Layout::Rgba)?
                            .transform(source.as_raw(), &mut target)
                            .map_err(|error| failed(&error.to_string()))?;
                        rebuild(width, height, target).map(DynamicImage::ImageRgba8)
                    }
                    (false, true) => {
                        let source = image.into_luma_alpha8();
                        let mut target = vec![0u8; source.as_raw().len() * 2];
                        self.narrow(self.layout(true))?
                            .transform(source.as_raw(), &mut target)
                            .map_err(|error| failed(&error.to_string()))?;
                        rebuild(width, height, target).map(DynamicImage::ImageRgba8)
                    }
                    (true, false) => self
                        .wide_rgba(&image.into_rgba16())
                        .map(DynamicImage::ImageRgba16),
                    (true, true) => {
                        let source = image.into_luma_alpha16();
                        let mut target = vec![0u16; source.as_raw().len() * 2];
                        self.wide(self.layout(true))?
                            .transform(source.as_raw(), &mut target)
                            .map_err(|error| failed(&error.to_string()))?;
                        rebuild(width, height, target).map(DynamicImage::ImageRgba16)
                    }
                }
            }
        }
    }

    fn wide_rgba(&self, source: &Rgba16) -> Result<Rgba16, MediaError> {
        let mut target = vec![0u16; source.as_raw().len()];
        self.wide(Layout::Rgba)?
            .transform(source.as_raw(), &mut target)
            .map_err(|error| failed(&error.to_string()))?;
        rebuild(source.width(), source.height(), target)
    }
}

fn rebuild<T>(
    width: u32,
    height: u32,
    samples: Vec<T>,
) -> Result<ImageBuffer<Rgba<T>, Vec<T>>, MediaError>
where
    Rgba<T>: image::Pixel<Subpixel = T>,
{
    ImageBuffer::from_raw(width, height, samples)
        .ok_or_else(|| MediaError::Decode("converted pixels do not match the image extent".into()))
}
