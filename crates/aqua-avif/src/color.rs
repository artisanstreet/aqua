use crate::decoder::{Chroma, Picture, Plane};
use crate::{AvifError, Cicp, Color, Rgba, Samples};

const MATRIX_IDENTITY: u32 = 0;
const MATRIX_BT709: u32 = 1;
const MATRIX_FCC: u32 = 4;
const MATRIX_SMPTE240: u32 = 7;
const MATRIX_YCGCO: u32 = 8;
const MATRIX_BT2020_NCL: u32 = 9;
const MATRIX_BT2020_CL: u32 = 10;
const MATRIX_CHROMATICITY_NCL: u32 = 12;
const MATRIX_CHROMATICITY_CL: u32 = 13;
const PRIMARIES_BT2020: u32 = 9;
const PRIMARIES_DISPLAY_P3: u32 = 12;

#[derive(Clone, Copy)]
struct Levels {
    luma_offset: f32,
    luma_scale: f32,
    chroma_offset: f32,
    chroma_scale: f32,
}

impl Levels {
    fn new(depth: u32, full_range: bool) -> Self {
        let peak = ((1u32 << depth) - 1) as f32;
        let unit = (1u32 << (depth - 8)) as f32;
        let chroma_offset = (1u32 << (depth - 1)) as f32;
        match full_range {
            true => Self {
                luma_offset: 0.0,
                luma_scale: 1.0 / peak,
                chroma_offset,
                chroma_scale: 1.0 / peak,
            },
            false => Self {
                luma_offset: 16.0 * unit,
                luma_scale: 1.0 / (219.0 * unit),
                chroma_offset,
                chroma_scale: 1.0 / (224.0 * unit),
            },
        }
    }

    fn luma(self, sample: f32) -> f32 {
        (sample - self.luma_offset) * self.luma_scale
    }

    fn chroma(self, sample: f32) -> f32 {
        (sample - self.chroma_offset) * self.chroma_scale
    }
}

trait Quantize: Copy {
    fn quantize(value: f32) -> Self;
    fn level(self) -> f32;
}

impl Quantize for u8 {
    fn quantize(value: f32) -> Self {
        (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
    }

    fn level(self) -> f32 {
        f32::from(self) / 255.0
    }
}

impl Quantize for u16 {
    fn quantize(value: f32) -> Self {
        (value.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16
    }

    fn level(self) -> f32 {
        f32::from(self) / 65535.0
    }
}

#[derive(Clone, Copy)]
enum Matrix {
    Identity,
    YCgCo,
    Weighted { red: f32, blue: f32 },
}

fn matrix(code: u32, primaries: u32) -> Matrix {
    let weighted = |red, blue| Matrix::Weighted { red, blue };
    match (code, primaries) {
        (MATRIX_IDENTITY, _) => Matrix::Identity,
        (MATRIX_YCGCO, _) => Matrix::YCgCo,
        (MATRIX_BT709, _) => weighted(0.2126, 0.0722),
        (MATRIX_FCC, _) => weighted(0.30, 0.11),
        (MATRIX_SMPTE240, _) => weighted(0.212, 0.087),
        (MATRIX_BT2020_NCL | MATRIX_BT2020_CL, _) => weighted(0.2627, 0.0593),
        (MATRIX_CHROMATICITY_NCL | MATRIX_CHROMATICITY_CL, PRIMARIES_BT2020) => {
            weighted(0.2627, 0.0593)
        }
        (MATRIX_CHROMATICITY_NCL | MATRIX_CHROMATICITY_CL, PRIMARIES_DISPLAY_P3) => {
            weighted(0.2290, 0.0793)
        }
        (MATRIX_CHROMATICITY_NCL | MATRIX_CHROMATICITY_CL, _) => weighted(0.2126, 0.0722),
        _ => weighted(0.299, 0.114),
    }
}

struct ChromaPlanes<'a> {
    blue: Plane<'a>,
    red: Plane<'a>,
    horizontal: usize,
    vertical: usize,
}

fn checked_depth(picture: &Picture<'_>) -> Result<u32, AvifError> {
    match picture.depth() {
        depth @ 8..=16 => Ok(depth),
        _ => Err(AvifError::Unsupported("bit depth")),
    }
}

fn convert<T: Quantize>(
    picture: &Picture<'_>,
    luma: &Plane<'_>,
    chroma: Option<&ChromaPlanes<'_>>,
) -> Vec<T> {
    let (width, height) = (picture.width(), picture.height());
    let levels = Levels::new(picture.depth(), picture.full_range());
    let matrix = matrix(picture.matrix(), picture.primaries());
    let opaque = T::quantize(1.0);
    let mut pixels = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let light = luma.sample(x, y);
            let [red, green, blue] = match chroma {
                None => [levels.luma(light); 3],
                Some(planes) => {
                    let (cx, cy) = (x >> planes.horizontal, y >> planes.vertical);
                    let (u, v) = (planes.blue.sample(cx, cy), planes.red.sample(cx, cy));
                    match matrix {
                        Matrix::Identity => [levels.luma(v), levels.luma(light), levels.luma(u)],
                        Matrix::YCgCo => {
                            let (light, green, orange) =
                                (levels.luma(light), levels.chroma(u), levels.chroma(v));
                            let base = light - green;
                            [base + orange, light + green, base - orange]
                        }
                        Matrix::Weighted {
                            red: red_weight,
                            blue: blue_weight,
                        } => {
                            let light = levels.luma(light);
                            let red = light + 2.0 * (1.0 - red_weight) * levels.chroma(v);
                            let blue = light + 2.0 * (1.0 - blue_weight) * levels.chroma(u);
                            let green = (light - red_weight * red - blue_weight * blue)
                                / (1.0 - red_weight - blue_weight);
                            [red, green, blue]
                        }
                    }
                }
            };
            pixels.extend_from_slice(&[
                T::quantize(red),
                T::quantize(green),
                T::quantize(blue),
                opaque,
            ]);
        }
    }
    pixels
}

pub fn rgba(picture: &Picture<'_>, declared: Option<Color>) -> Result<Rgba, AvifError> {
    let depth = checked_depth(picture)?;
    let (width, height) = (picture.width(), picture.height());
    let luma = picture.plane(0)?;
    if luma.width != width || luma.height != height {
        return Err(AvifError::Unsupported("plane extent"));
    }
    let chroma = match picture.chroma()? {
        Chroma::Monochrome => None,
        Chroma::Subsampled {
            horizontal,
            vertical,
        } => Some(ChromaPlanes {
            blue: picture.plane(1)?,
            red: picture.plane(2)?,
            horizontal: usize::from(horizontal),
            vertical: usize::from(vertical),
        }),
    };
    let samples = match depth {
        8 => Samples::Eight(convert(picture, &luma, chroma.as_ref())),
        _ => Samples::Sixteen(convert(picture, &luma, chroma.as_ref())),
    };
    let coded = Cicp {
        primaries: u16::try_from(picture.primaries())
            .expect("invariant: AV1 sequence headers code colour primaries in eight bits"),
        transfer: u16::try_from(picture.transfer())
            .expect("invariant: AV1 sequence headers code transfer characteristics in eight bits"),
    };
    Ok(Rgba {
        width: u32::try_from(width).map_err(|_| AvifError::Unsupported("plane extent"))?,
        height: u32::try_from(height).map_err(|_| AvifError::Unsupported("plane extent"))?,
        samples,
        color: declared.unwrap_or(Color::Coded(coded)),
    })
}

fn straighten<T: Quantize>(
    pixels: &mut [T],
    plane: &Plane<'_>,
    levels: Levels,
    premultiplied: bool,
) {
    for (index, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let alpha = levels
            .luma(plane.sample(index % plane.width, index / plane.width))
            .clamp(0.0, 1.0);
        if premultiplied && alpha > 0.0 {
            for channel in &mut pixel[..3] {
                *channel = T::quantize(channel.level() / alpha);
            }
        }
        pixel[3] = T::quantize(alpha);
    }
}

pub fn apply_alpha(
    image: &mut Rgba,
    picture: &Picture<'_>,
    premultiplied: bool,
) -> Result<(), AvifError> {
    let depth = checked_depth(picture)?;
    let plane = picture.plane(0)?;
    if plane.width != image.width as usize || plane.height != image.height as usize {
        return Err(AvifError::Unsupported("alpha extent"));
    }
    let levels = Levels::new(depth, picture.full_range());
    match &mut image.samples {
        Samples::Eight(pixels) => straighten(pixels, &plane, levels, premultiplied),
        Samples::Sixteen(pixels) => straighten(pixels, &plane, levels, premultiplied),
    }
    Ok(())
}
