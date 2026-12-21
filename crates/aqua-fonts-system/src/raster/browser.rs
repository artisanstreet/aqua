use std::cell::Cell;
use std::collections::HashMap;
use std::fmt::Write as _;

use wasm_bindgen::{JsCast, JsValue};
use web_sys::js_sys::Reflect;
use web_sys::{
    CanvasRenderingContext2d, ContextAttributes2d, FontFace, FontFaceDescriptors,
    FontFaceLoadStatus, FontFaceSet, HtmlCanvasElement,
};

use super::canvas::{self, BrowserGlyph, CanvasFrame, CanvasTexts};
use super::{DesktopText, Ink, NativeGlyph, NativeRasterRequest, TextBlend, Variation};
use crate::{Generic, Stretch};

const MARGIN: i32 = 2;

type FaceKey = (usize, u32);

type VariationKey = Vec<([u8; 4], u32)>;

thread_local! {
    static NEXT_FAMILY: Cell<u64> = const { Cell::new(0) };
}

struct Face {
    texts: CanvasTexts,
    data: harfrust::ShaperData,
    instances: HashMap<VariationKey, Option<Instance>>,
}

struct Instance {
    fonts: FontFaceSet,
    face: FontFace,
    family: String,
    variations: Option<harfrust::ShaperInstance>,
    verified: HashMap<u16, Option<String>>,
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.fonts.delete(&self.face);
    }
}

struct Surface {
    canvas: HtmlCanvasElement,
    context: CanvasRenderingContext2d,
}

pub struct Impl {
    surface: Surface,
    fonts: FontFaceSet,
    faces: HashMap<FaceKey, Option<Face>>,
}

fn report<T>(result: Result<T, JsValue>, operation: &str) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            web_sys::console::warn_2(&JsValue::from_str(operation), &error);
            None
        }
    }
}

impl Impl {
    pub fn new() -> Option<Self> {
        let document = web_sys::window()?.document()?;
        Some(Self {
            surface: Surface::new(false)?,
            fonts: document.fonts(),
            faces: HashMap::new(),
        })
    }

    pub fn blend(&self) -> TextBlend {
        TextBlend::InkMatched
    }

    pub fn follow_desktop(&mut self, _desktop: DesktopText) -> bool {
        false
    }

    pub fn ink(&self, luminance: f32) -> Ink {
        canvas::ink_band(luminance)
    }

    pub fn rasterize(&mut self, req: &NativeRasterRequest<'_>) -> Option<NativeGlyph> {
        let face_key = (req.face.bytes().as_ptr() as usize, req.face.index());
        let face = self
            .faces
            .entry(face_key)
            .or_insert_with(|| report(Face::parse(req), "read canvas font"))
            .as_mut()?;
        let instance = face
            .instances
            .entry(variation_key(req.variations))
            .or_insert_with(|| report(Instance::register(&self.fonts, req), "register canvas font"))
            .as_mut()?;
        let text = instance
            .verified
            .entry(req.glyph_id)
            .or_insert_with(|| {
                let font = harfrust::FontRef::from_index(req.face.bytes(), req.face.index())
                    .expect("invariant: the canvas font was already parsed by harfrust");
                let shaper = face
                    .data
                    .shaper(&font)
                    .instance(instance.variations.as_ref())
                    .build();
                face.texts.text(&shaper, req.glyph_id)
            })
            .as_deref()?;
        let font = format!("{}px \"{}\"", req.size_px, instance.family);
        let (frame, pixels) = self
            .surface
            .paint(&font, text, req.subpixel_x, Some(req.ink))?;
        Some(canvas::recover(&pixels, canvas::ink_grey(req.ink), frame))
    }
}

impl Surface {
    fn new(alpha: bool) -> Option<Self> {
        let document = web_sys::window()?.document()?;
        let canvas: HtmlCanvasElement =
            report(document.create_element("canvas"), "create font canvas")?.unchecked_into();
        let attributes = ContextAttributes2d::new();
        attributes.set_alpha(alpha);
        attributes.set_will_read_frequently(true);
        let context = report(
            canvas.get_context_with_context_options("2d", &attributes),
            "create font canvas context",
        )??
        .unchecked_into();
        Some(Self { canvas, context })
    }

    fn paint(
        &self,
        font: &str,
        text: &str,
        subpixel: f32,
        ink: Option<Ink>,
    ) -> Option<(CanvasFrame, Vec<u8>)> {
        self.context.set_font(font);
        let metrics = report(self.context.measure_text(text), "measure canvas glyph")?;
        if metrics.actual_bounding_box_left() + metrics.actual_bounding_box_right() <= 0.0 {
            return None;
        }
        let x = f64::from(subpixel);
        let left = (x - metrics.actual_bounding_box_left()).floor() as i32 - MARGIN;
        let right = (x + metrics.actual_bounding_box_right()).ceil() as i32 + MARGIN;
        let top = metrics.actual_bounding_box_ascent().ceil() as i32 + MARGIN;
        let bottom = -(metrics.actual_bounding_box_descent().ceil() as i32) - MARGIN;
        let width =
            u32::try_from(right - left).expect("invariant: canvas text has non-negative width");
        let height =
            u32::try_from(top - bottom).expect("invariant: canvas text has non-negative height");
        if self.canvas.width() < width || self.canvas.height() < height {
            self.canvas.set_width(self.canvas.width().max(width));
            self.canvas.set_height(self.canvas.height().max(height));
            self.context.set_font(font);
        }
        match ink {
            Some(ink) => {
                let ink = canvas::ink_grey(ink);
                self.context
                    .set_fill_style_str(&grey(canvas::paper_for(ink)));
                self.context
                    .fill_rect(0.0, 0.0, f64::from(width), f64::from(height));
                self.context.set_fill_style_str(&grey(ink));
            }
            None => {
                self.context
                    .clear_rect(0.0, 0.0, f64::from(width), f64::from(height));
                self.context.set_fill_style_str("white");
            }
        }
        report(
            self.context
                .fill_text(text, x - f64::from(left), f64::from(top)),
            "draw canvas glyph",
        )?;
        let pixels = report(
            self.context
                .get_image_data(0.0, 0.0, f64::from(width), f64::from(height)),
            "read canvas glyph",
        )?
        .data();
        Some((
            CanvasFrame {
                left,
                top,
                width,
                height,
            },
            pixels.0,
        ))
    }
}

thread_local! {
    static FALLBACK: Option<Surface> = Surface::new(true);
}

#[derive(Clone, Copy)]
pub struct BrowserFont {
    pub family: Generic,
    pub size_px: f32,
    pub weight: u16,
    pub stretch: Stretch,
    pub italic: bool,
}

#[derive(Clone, Copy)]
pub struct BrowserMetrics {
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
}

impl BrowserFont {
    fn css(self) -> String {
        let family = match self.family {
            Generic::SansSerif => "sans-serif",
            Generic::Serif => "serif",
            Generic::Monospace => "monospace",
            Generic::Cursive => "cursive",
            Generic::Fantasy => "fantasy",
            Generic::Emoji => "emoji, sans-serif",
        };
        let slant = if self.italic { "italic " } else { "" };
        let stretch = if self.stretch == Stretch::CONDENSED {
            "condensed "
        } else if self.stretch == Stretch::EXPANDED {
            "expanded "
        } else {
            ""
        };
        let weight = self.weight.clamp(1, 1000);
        format!("{slant}{weight} {stretch}{}px {family}", self.size_px)
    }

    pub fn measure(self, text: &str) -> Option<BrowserMetrics> {
        FALLBACK.with(|surface| {
            let context = &surface.as_ref()?.context;
            context.set_font(&self.css());
            let metrics = report(context.measure_text(text), "measure browser font")?;
            let metric = |font: f64, ink: f64, ratio| {
                if font.is_finite() && font > 0.0 {
                    font as f32
                } else {
                    (ink as f32).max(ratio * self.size_px)
                }
            };
            Some(BrowserMetrics {
                width: metrics.width() as f32,
                ascent: metric(
                    metrics.font_bounding_box_ascent(),
                    metrics.actual_bounding_box_ascent(),
                    0.8,
                ),
                descent: metric(
                    metrics.font_bounding_box_descent(),
                    metrics.actual_bounding_box_descent(),
                    0.2,
                ),
            })
        })
    }

    pub fn rasterize(self, text: &str, subpixel: f32) -> Option<BrowserGlyph> {
        FALLBACK.with(|surface| {
            let (frame, pixels) = surface.as_ref()?.paint(&self.css(), text, subpixel, None)?;
            Some(canvas::transparent(pixels, frame))
        })
    }
}

impl Face {
    fn parse(req: &NativeRasterRequest<'_>) -> Result<Self, JsValue> {
        let index = req.face.index();
        let source = |why| JsValue::from_str(&format!("face {index}: {why}"));
        let font = skrifa::FontRef::from_index(req.face.bytes(), index)
            .map_err(|e| source(e.to_string()))?;
        let texts = CanvasTexts::of(&font).map_err(|e| source(e.to_string()))?;
        let harf = harfrust::FontRef::from_index(req.face.bytes(), index)
            .map_err(|e| source(e.to_string()))?;
        Ok(Self {
            texts,
            data: harfrust::ShaperData::new(&harf),
            instances: HashMap::new(),
        })
    }
}

impl Instance {
    fn register(fonts: &FontFaceSet, req: &NativeRasterRequest<'_>) -> Result<Self, JsValue> {
        let family = NEXT_FAMILY.with(|next| {
            let id = next.get();
            next.set(id + 1);
            format!("aqua-native-{id}")
        });
        let descriptors = FontFaceDescriptors::new();
        let settings = variation_settings(req.variations);
        descriptors.set_variation_settings(&settings);
        let bytes = canvas::standalone(req.face.bytes(), req.face.index())
            .map_err(|error| JsValue::from_str(&error.to_string()))?;
        let face = FontFace::new_with_u8_array_and_descriptors(&family, &bytes, &descriptors)?;
        if face.status() != FontFaceLoadStatus::Loaded {
            return Err(JsValue::from_str("the browser declined the font face"));
        }
        let variations = if req.variations.is_empty() {
            None
        } else {
            let accepted = Reflect::get(&face, &JsValue::from_str("variationSettings"))?
                .as_string()
                .is_some_and(|value| !value.is_empty() && value != "normal");
            if !accepted {
                return Err(JsValue::from_str("font variation settings unavailable"));
            }
            let font = harfrust::FontRef::from_index(req.face.bytes(), req.face.index())
                .expect("invariant: a canvas font is parsed before registration");
            Some(harfrust::ShaperInstance::from_variations(
                &font,
                req.variations.iter().map(|v| harfrust::Variation {
                    tag: harfrust::Tag::new(&v.tag),
                    value: v.value,
                }),
            ))
        };
        fonts.add(&face)?;
        Ok(Self {
            fonts: fonts.clone(),
            family,
            face,
            variations,
            verified: HashMap::new(),
        })
    }
}

fn variation_settings(variations: &[Variation]) -> String {
    match variations {
        [] => "normal".to_string(),
        variations => variations
            .iter()
            .fold(String::new(), |mut settings, variation| {
                let separator = if settings.is_empty() { "" } else { ", " };
                let tag = String::from_utf8_lossy(&variation.tag);
                write!(settings, "{separator}\"{tag}\" {}", variation.value)
                    .expect("invariant: writing to a String cannot fail");
                settings
            }),
    }
}

fn variation_key(variations: &[Variation]) -> Vec<([u8; 4], u32)> {
    variations
        .iter()
        .map(|variation| (variation.tag, variation.value.to_bits()))
        .collect()
}

fn grey(level: u8) -> String {
    format!("rgb({level} {level} {level})")
}
