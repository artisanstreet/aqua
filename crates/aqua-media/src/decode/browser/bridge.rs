use std::time::Duration;

use js_sys::{Object, Promise, Reflect, Uint8Array};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    Blob, BlobPropertyBag, ColorSpaceConversion, ImageBitmap, ImageBitmapOptions, ImageOrientation,
    MessageChannel, OffscreenCanvas, PremultiplyAlpha, ResizeQuality, WorkerGlobalScope,
};

use super::super::animation::{AnimationBudget, AnimationFrame, DecodedAnimation};
use super::super::still::StillFormat;
use super::super::still::{admitted, admitted_whole, validate_dimensions, validate_whole, Still};
use super::super::{DecodedImage, MediaError};
use super::{loops_from_repetitions, mime, Extent};

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = OffscreenCanvasRenderingContext2D)]
    type Context2d;
    #[wasm_bindgen(method, catch, js_name = drawImage)]
    fn draw_image(this: &Context2d, image: &JsValue, x: f64, y: f64) -> Result<(), JsValue>;
    #[wasm_bindgen(method, catch, js_name = getImageData)]
    fn get_image_data(
        this: &Context2d,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Result<web_sys::ImageData, JsValue>;

    #[wasm_bindgen(js_name = ImageDecoder)]
    type SequenceDecoder;
    #[wasm_bindgen(constructor, catch, js_class = "ImageDecoder")]
    fn new(init: &Object) -> Result<SequenceDecoder, JsValue>;
    #[wasm_bindgen(method, getter)]
    fn tracks(this: &SequenceDecoder) -> Tracks;
    #[wasm_bindgen(method, catch)]
    fn decode(this: &SequenceDecoder, options: &Object) -> Result<Promise, JsValue>;
    #[wasm_bindgen(method)]
    fn close(this: &SequenceDecoder);

    type Tracks;
    #[wasm_bindgen(method, getter)]
    fn ready(this: &Tracks) -> Promise;
    #[wasm_bindgen(method, getter, js_name = selectedTrack)]
    fn selected_track(this: &Tracks) -> Option<Track>;

    type Track;
    #[wasm_bindgen(method, getter, js_name = frameCount)]
    fn frame_count(this: &Track) -> u32;
    #[wasm_bindgen(method, getter, js_name = repetitionCount)]
    fn repetition_count(this: &Track) -> f64;

    type Decoded;
    #[wasm_bindgen(method, getter)]
    fn image(this: &Decoded) -> VideoFrame;

    type VideoFrame;
    #[wasm_bindgen(method, getter, js_name = displayWidth)]
    fn display_width(this: &VideoFrame) -> u32;
    #[wasm_bindgen(method, getter, js_name = displayHeight)]
    fn display_height(this: &VideoFrame) -> u32;
    #[wasm_bindgen(method, getter)]
    fn duration(this: &VideoFrame) -> Option<f64>;
    #[wasm_bindgen(method, js_name = close)]
    fn close_frame(this: &VideoFrame);
}

pub enum Sequence {
    Animated(DecodedAnimation),
    Poster(Still),
}

fn failure(step: &'static str) -> impl Fn(JsValue) -> MediaError {
    move |error| {
        let message = Reflect::get(&error, &"message".into())
            .map_or_else(|_| error.as_string(), |message| message.as_string())
            .unwrap_or_else(|| format!("{error:?}"));
        MediaError::Decode(format!("browser {step}: {message}"))
    }
}

struct Bitmap(ImageBitmap);

impl Drop for Bitmap {
    fn drop(&mut self) {
        self.0.close();
    }
}

struct Frame(VideoFrame);

impl Drop for Frame {
    fn drop(&mut self) {
        self.0.close_frame();
    }
}

struct Decoder(SequenceDecoder);

impl Drop for Decoder {
    fn drop(&mut self) {
        self.0.close();
    }
}

enum Scope {
    Window(web_sys::Window),
    Worker(WorkerGlobalScope),
}

fn scope() -> Result<Scope, MediaError> {
    let global = js_sys::global();
    match (
        global.clone().dyn_into::<web_sys::Window>(),
        global.dyn_into::<WorkerGlobalScope>(),
    ) {
        (Ok(window), _) => Ok(Scope::Window(window)),
        (_, Ok(worker)) => Ok(Scope::Worker(worker)),
        (Err(_), Err(_)) => Err(MediaError::Decode(
            "browser decoding needs a window or worker scope".into(),
        )),
    }
}

async fn bitmap(
    source: Result<Promise, JsValue>,
    step: &'static str,
) -> Result<Bitmap, MediaError> {
    let decoded = JsFuture::from(source.map_err(failure(step))?)
        .await
        .map_err(failure(step))?;
    Ok(Bitmap(decoded.unchecked_into()))
}

fn bitmap_options() -> ImageBitmapOptions {
    let options = ImageBitmapOptions::new();
    options.set_premultiply_alpha(PremultiplyAlpha::None);
    options.set_color_space_conversion(ColorSpaceConversion::Default);
    options.set_image_orientation(ImageOrientation::FromImage);
    options
}

async fn decode_blob(blob: &Blob) -> Result<Bitmap, MediaError> {
    let options = bitmap_options();
    let promise = match scope()? {
        Scope::Window(window) => {
            window.create_image_bitmap_with_blob_and_image_bitmap_options(blob, &options)
        }
        Scope::Worker(worker) => {
            worker.create_image_bitmap_with_blob_and_image_bitmap_options(blob, &options)
        }
    };
    bitmap(promise, "decode").await
}

async fn resize(source: &Bitmap, (width, height): (u32, u32)) -> Result<Bitmap, MediaError> {
    let options = bitmap_options();
    options.set_resize_width(width);
    options.set_resize_height(height);
    options.set_resize_quality(ResizeQuality::High);
    let promise = match scope()? {
        Scope::Window(window) => window
            .create_image_bitmap_with_image_bitmap_and_image_bitmap_options(&source.0, &options),
        Scope::Worker(worker) => worker
            .create_image_bitmap_with_image_bitmap_and_image_bitmap_options(&source.0, &options),
    };
    bitmap(promise, "resize").await
}

fn read_pixels(source: &JsValue, width: u32, height: u32) -> Result<Vec<u8>, MediaError> {
    let canvas = OffscreenCanvas::new(width, height).map_err(failure("open canvas"))?;
    let settings = Object::new();
    Reflect::set(&settings, &"willReadFrequently".into(), &JsValue::TRUE)
        .map_err(failure("configure canvas"))?;
    let context = canvas
        .get_context_with_context_options("2d", &settings)
        .map_err(failure("open canvas context"))?
        .ok_or_else(|| MediaError::Decode("browser canvas has no 2d context".into()))?
        .unchecked_into::<Context2d>();
    context
        .draw_image(source, 0.0, 0.0)
        .map_err(failure("draw image"))?;
    let data = context
        .get_image_data(0.0, 0.0, f64::from(width), f64::from(height))
        .map_err(failure("read pixels"))?;
    Ok(data.data().0)
}

fn blob(bytes: &[u8], format: StillFormat) -> Result<Blob, MediaError> {
    let parts = js_sys::Array::of1(&Uint8Array::from(bytes));
    let properties = BlobPropertyBag::new();
    properties.set_type(mime(format));
    Blob::new_with_u8_array_sequence_and_options(&parts, &properties).map_err(failure("wrap bytes"))
}

fn fits(max_bytes: u64, (width, height): (u32, u32)) -> Result<(), MediaError> {
    match u64::from(width) * u64::from(height) * 4 > max_bytes {
        true => Err(MediaError::OverBudget),
        false => Ok(()),
    }
}

pub async fn still(bytes: &[u8], extent: Extent, max_bytes: u64) -> Result<Still, MediaError> {
    let (format, _) = match extent {
        Extent::Detail(_) => admitted(bytes)?,
        Extent::Whole => admitted_whole(bytes)?,
    };
    render(bytes, format, extent, max_bytes).await
}

fn admit(extent: Extent, source: (u32, u32)) -> Result<(), MediaError> {
    validate_dimensions(source)?;
    match extent {
        Extent::Detail(_) => Ok(()),
        Extent::Whole => validate_whole(source),
    }
}

async fn render(
    bytes: &[u8],
    format: StillFormat,
    extent: Extent,
    max_bytes: u64,
) -> Result<Still, MediaError> {
    let decoded = decode_blob(&blob(bytes, format)?).await?;
    let source = (decoded.0.width(), decoded.0.height());
    admit(extent, source)?;
    let target = match extent {
        Extent::Detail(detail) => detail.fit(source),
        Extent::Whole => source,
    };
    fits(max_bytes, target)?;
    let shown = match target == source {
        true => decoded,
        false => resize(&decoded, target).await?,
    };
    let pixels = read_pixels(&shown.0, target.0, target.1)?;
    Ok(Still {
        image: DecodedImage::from_rgba(target.0, target.1, pixels)?,
        source,
    })
}

pub fn decodes_sequences() -> bool {
    Reflect::has(&js_sys::global(), &"ImageDecoder".into())
        .expect("invariant: the global scope is an object")
}

pub async fn sequence(
    bytes: &[u8],
    poster: Extent,
    budget: AnimationBudget,
) -> Result<Sequence, MediaError> {
    if !decodes_sequences() {
        return render(bytes, StillFormat::Avif, poster, budget.max_bytes)
            .await
            .map(Sequence::Poster);
    }
    let format = StillFormat::Avif;
    let init = Object::new();
    let set = |key: &str, value: &JsValue| {
        Reflect::set(&init, &key.into(), value).map_err(failure("configure sequence decoder"))
    };
    set("type", &mime(format).into())?;
    set("data", &Uint8Array::from(bytes))?;
    set("colorSpaceConversion", &"default".into())?;
    set("preferAnimation", &JsValue::TRUE)?;
    let decoder = Decoder(SequenceDecoder::new(&init).map_err(failure("open sequence decoder"))?);
    JsFuture::from(decoder.0.tracks().ready())
        .await
        .map_err(failure("read sequence tracks"))?;
    let track = decoder
        .0
        .tracks()
        .selected_track()
        .ok_or_else(|| MediaError::Decode("browser found no image track".into()))?;
    let count = track.frame_count();
    if count as usize > budget.max_frames {
        return Err(MediaError::OverBudget);
    }
    let mut remaining = budget.max_bytes;
    let mut frames = Vec::with_capacity(count as usize);
    for index in 0..count {
        let options = Object::new();
        Reflect::set(&options, &"frameIndex".into(), &index.into())
            .map_err(failure("select sequence frame"))?;
        let decoded = JsFuture::from(
            decoder
                .0
                .decode(&options)
                .map_err(failure("decode frame"))?,
        )
        .await
        .map_err(failure("decode frame"))?
        .unchecked_into::<Decoded>();
        let frame = Frame(decoded.image());
        let extent = (frame.0.display_width(), frame.0.display_height());
        admit(Extent::Whole, extent)?;
        let bytes = u64::from(extent.0) * u64::from(extent.1) * 4;
        remaining = remaining.checked_sub(bytes).ok_or(MediaError::OverBudget)?;
        let pixels = read_pixels(&frame.0, extent.0, extent.1)?;
        let delay = frame.0.duration().map_or(Duration::ZERO, |micros| {
            Duration::from_secs_f64(micros.max(0.0) / 1e6)
        });
        frames.push(AnimationFrame {
            image: DecodedImage::from_rgba(extent.0, extent.1, pixels)?,
            delay: delay.max(budget.minimum_delay),
        });
        drop(frame);
        yield_now().await?;
    }
    DecodedAnimation::new(frames, loops_from_repetitions(track.repetition_count()))
        .map(Sequence::Animated)
}

pub async fn yield_now() -> Result<(), MediaError> {
    let channel = MessageChannel::new().map_err(failure("open yield channel"))?;
    let promise = Promise::new(&mut |resolve, _| channel.port1().set_onmessage(Some(&resolve)));
    channel
        .port2()
        .post_message(&JsValue::NULL)
        .map_err(failure("post yield message"))?;
    JsFuture::from(promise)
        .await
        .map(drop)
        .map_err(failure("yield"))
}
