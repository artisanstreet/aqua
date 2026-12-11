use std::collections::HashMap;
use std::fmt::Write as _;

use skrifa::FontRef;
use wasm_bindgen::JsCast;
use web_sys::{
    CanvasRenderingContext2d, ContextAttributes2d, FontFace, FontFaceDescriptors,
    FontFaceLoadStatus, FontFaceSet, HtmlCanvasElement,
};

use super::canvas::{self, CanvasCharacters, CanvasFrame};
use super::{DesktopText, Ink, NativeGlyph, NativeRasterRequest, TextBlend, Variation};

const MARGIN: i32 = 2;

type FaceKey = (usize, u32);

type InstanceKey = (FaceKey, Vec<([u8; 4], u32)>);

enum Face {
    Drawable(CanvasCharacters),
    Collection,
    Unparsed,
}

enum Instance {
    Loaded(String),
    Refused,
}

pub struct Impl {
    canvas: HtmlCanvasElement,
    context: CanvasRenderingContext2d,
    fonts: FontFaceSet,
    faces: HashMap<FaceKey, Face>,
    instances: HashMap<InstanceKey, Instance>,
}

impl Impl {
    pub fn new() -> Option<Self> {
        let document = web_sys::window()?.document()?;
        let canvas: HtmlCanvasElement = document.create_element("canvas").ok()?.dyn_into().ok()?;
        let attributes = ContextAttributes2d::new();
        attributes.set_alpha(false);
        attributes.set_will_read_frequently(true);
        let context: CanvasRenderingContext2d = canvas
            .get_context_with_context_options("2d", &attributes)
            .ok()??
            .dyn_into()
            .ok()?;
        Some(Self {
            canvas,
            context,
            fonts: document.fonts(),
            faces: HashMap::new(),
            instances: HashMap::new(),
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
        let character = match self.faces.entry(face_key).or_insert_with(|| face(req)) {
            Face::Drawable(characters) => characters.character(req.glyph_id)?,
            Face::Collection | Face::Unparsed => return None,
        };
        let family = match self.instance(face_key, req) {
            Instance::Loaded(family) => family.clone(),
            Instance::Refused => return None,
        };
        let text = character.to_string();
        let font = format!("{}px \"{family}\"", req.size_px);
        self.context.set_font(&font);
        let metrics = self.context.measure_text(&text).ok()?;
        if metrics.actual_bounding_box_left() + metrics.actual_bounding_box_right() <= 0.0 {
            return None;
        }
        let x = f64::from(req.subpixel_x);
        let left = (x - metrics.actual_bounding_box_left()).floor() as i32 - MARGIN;
        let right = (x + metrics.actual_bounding_box_right()).ceil() as i32 + MARGIN;
        let top = metrics.actual_bounding_box_ascent().ceil() as i32 + MARGIN;
        let bottom = -(metrics.actual_bounding_box_descent().ceil() as i32) - MARGIN;
        let width = u32::try_from(right - left).ok()?;
        let height = u32::try_from(top - bottom).ok()?;
        if self.canvas.width() < width || self.canvas.height() < height {
            self.canvas.set_width(self.canvas.width().max(width));
            self.canvas.set_height(self.canvas.height().max(height));
            self.context.set_font(&font);
        }
        let ink = canvas::ink_grey(req.ink);
        let paper = canvas::paper_for(ink);
        self.context.set_fill_style_str(&grey(paper));
        self.context
            .fill_rect(0.0, 0.0, f64::from(width), f64::from(height));
        self.context.set_fill_style_str(&grey(ink));
        self.context
            .fill_text(&text, x - f64::from(left), f64::from(top))
            .ok()?;
        let pixels = self
            .context
            .get_image_data(0.0, 0.0, f64::from(width), f64::from(height))
            .ok()?
            .data();
        Some(canvas::recover(
            &pixels,
            ink,
            CanvasFrame {
                left,
                top,
                width,
                height,
            },
        ))
    }

    fn instance(&mut self, face_key: FaceKey, req: &NativeRasterRequest<'_>) -> &Instance {
        let next = self.instances.len();
        let fonts = &self.fonts;
        self.instances
            .entry((face_key, variation_key(req.variations)))
            .or_insert_with(|| load(fonts, next, req))
    }
}

fn face(req: &NativeRasterRequest<'_>) -> Face {
    match (req.face.index(), FontRef::new(req.face.bytes())) {
        (0, Ok(font)) => Face::Drawable(CanvasCharacters::of(&font)),
        (0, Err(_)) => Face::Unparsed,
        _ => Face::Collection,
    }
}

fn load(fonts: &FontFaceSet, next: usize, req: &NativeRasterRequest<'_>) -> Instance {
    let family = format!("aqua-native-{next}");
    let descriptors = FontFaceDescriptors::new();
    descriptors.set_variation_settings(&variation_settings(req.variations));
    let loaded =
        FontFace::new_with_u8_array_and_descriptors(&family, req.face.bytes(), &descriptors)
            .into_iter()
            .filter(|face| face.status() == FontFaceLoadStatus::Loaded)
            .find_map(|face| fonts.add(&face).ok());
    match loaded {
        Some(_) => Instance::Loaded(family),
        None => Instance::Refused,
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
