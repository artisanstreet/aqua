use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;

use aqua_core::{InputEvent, Key, KeyEvent};
use aqua_shell::services::{Clipboard, ClipboardError, ClipboardImage};
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{Clamped, JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::js_sys::{Array, Object, Promise, Reflect};
use web_sys::{Event, EventTarget, ImageData};

use super::drops::PageDrop;
use super::transfer::{describe, BrowserFile, Bytes, ClipboardEvent, Transfer};
use super::{Listener, State};
use crate::services::{ClipboardContents, ClipboardFailure, ClipboardOperation};
use crate::Application;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = Clipboard)]
    type AsyncClipboard;

    #[wasm_bindgen(method, catch, js_name = writeText)]
    fn write_text(this: &AsyncClipboard, text: &str) -> Result<Promise, JsValue>;

    #[wasm_bindgen(method, catch)]
    fn write(this: &AsyncClipboard, items: &Array) -> Result<Promise, JsValue>;

    #[wasm_bindgen(method, catch, js_name = readText)]
    fn read_text(this: &AsyncClipboard) -> Result<Promise, JsValue>;

    #[wasm_bindgen(method, catch)]
    fn read(this: &AsyncClipboard) -> Result<Promise, JsValue>;

    #[wasm_bindgen(js_name = ClipboardItem)]
    type Item;

    #[wasm_bindgen(constructor, catch, js_class = "ClipboardItem")]
    fn new(parts: &Object) -> Result<Item, JsValue>;

    #[wasm_bindgen(method, getter)]
    fn types(this: &Item) -> Array;

    #[wasm_bindgen(method, catch, js_name = getType)]
    fn get_type(this: &Item, kind: &str) -> Result<Promise, JsValue>;

    #[wasm_bindgen(js_name = OffscreenCanvas)]
    type Offscreen;

    #[wasm_bindgen(constructor, catch, js_class = "OffscreenCanvas")]
    fn new(width: u32, height: u32) -> Result<Offscreen, JsValue>;

    #[wasm_bindgen(method, catch, js_name = getContext)]
    fn context(this: &Offscreen, kind: &str) -> Result<Option<Offscreen2d>, JsValue>;

    #[wasm_bindgen(method, catch, js_name = convertToBlob)]
    fn encode(this: &Offscreen, options: &Object) -> Result<Promise, JsValue>;

    type Offscreen2d;

    #[wasm_bindgen(method, catch, js_name = putImageData)]
    fn put(this: &Offscreen2d, image: &ImageData, x: f64, y: f64) -> Result<(), JsValue>;
}

const PLAIN: &str = "text/plain";
const HTML: &str = "text/html";
const PNG: &str = "image/png";

enum Phase {
    Idle,
    Copying { transfer: Transfer, wrote: bool },
}

enum Sink {
    Waiting(Vec<ClipboardFailure>),
    Reporting(Rc<dyn Fn(ClipboardFailure)>),
}

struct Board {
    known: ClipboardContents,
    phase: Phase,
    sink: Sink,
}

thread_local! {
    static PAGE: RefCell<Board> = const {
        RefCell::new(Board {
            known: ClipboardContents {
                text: None,
                html: None,
                image: None,
            },
            phase: Phase::Idle,
            sink: Sink::Waiting(Vec::new()),
        })
    };
}

fn with_board<R>(f: impl FnOnce(&mut Board) -> R) -> R {
    PAGE.with(|board| f(&mut board.borrow_mut()))
}

fn report(operation: ClipboardOperation, source: ClipboardError) {
    let failure = ClipboardFailure { operation, source };
    let reporting = with_board(|board| match &mut board.sink {
        Sink::Waiting(waiting) => {
            waiting.push(failure.clone());
            None
        }
        Sink::Reporting(sink) => Some(Rc::clone(sink)),
    });
    if let Some(sink) = reporting {
        sink(failure);
    }
}

pub(crate) fn report_failures(sink: Rc<dyn Fn(ClipboardFailure)>) {
    let waiting = with_board(|board| {
        match std::mem::replace(&mut board.sink, Sink::Reporting(Rc::clone(&sink))) {
            Sink::Waiting(waiting) => waiting,
            Sink::Reporting(_) => Vec::new(),
        }
    });
    waiting.into_iter().for_each(|failure| sink(failure));
}

fn os(error: &JsValue) -> ClipboardError {
    ClipboardError::Os(describe(error))
}

fn system_clipboard() -> Result<AsyncClipboard, ClipboardError> {
    let browser = web_sys::window().ok_or(ClipboardError::Unavailable("no browser window"))?;
    let clipboard = Reflect::get(&browser.navigator(), &"clipboard".into()).map_err(|e| os(&e))?;
    match clipboard.is_undefined() || clipboard.is_null() {
        true => Err(ClipboardError::Unavailable(
            "navigator.clipboard needs a secure context",
        )),
        false => Ok(clipboard.unchecked_into()),
    }
}

fn png(image: &ClipboardImage) -> Result<Promise, JsValue> {
    let width = u32::try_from(image.width()).map_err(|_| JsValue::from_str("image too wide"))?;
    let height = u32::try_from(image.height()).map_err(|_| JsValue::from_str("image too tall"))?;
    let canvas = Offscreen::new(width, height)?;
    let context = canvas
        .context("2d")?
        .ok_or_else(|| JsValue::from_str("OffscreenCanvas has no 2d context"))?;
    let pixels = ImageData::new_with_u8_clamped_array_and_sh(Clamped(image.rgba()), width, height)?;
    context.put(&pixels, 0.0, 0.0)?;
    let options = Object::new();
    Reflect::set(&options, &"type".into(), &PNG.into())?;
    canvas.encode(&options)
}

fn item(contents: &ClipboardContents) -> Result<Item, JsValue> {
    let parts = Object::new();
    if let Some(text) = &contents.text {
        Reflect::set(&parts, &PLAIN.into(), &Bytes::of_text(text, PLAIN)?.into())?;
    }
    if let Some(html) = &contents.html {
        Reflect::set(&parts, &HTML.into(), &Bytes::of_text(html, HTML)?.into())?;
    }
    if let Some(image) = &contents.image {
        Reflect::set(&parts, &PNG.into(), &png(image)?.into())?;
    }
    Item::new(&parts)
}

fn start_write(contents: &ClipboardContents) -> Result<Promise, ClipboardError> {
    let clipboard = system_clipboard()?;
    match contents {
        ClipboardContents {
            text,
            html: None,
            image: None,
        } => clipboard.write_text(text.as_deref().unwrap_or_default()),
        contents => item(contents).and_then(|item| clipboard.write(&Array::of1(&item))),
    }
    .map_err(|error| os(&error))
}

pub(crate) fn write(
    contents: ClipboardContents,
) -> impl Future<Output = Result<(), ClipboardError>> {
    let started = start_write(&contents);
    with_board(|board| board.known = contents);
    async move {
        JsFuture::from(started?)
            .await
            .map(drop)
            .map_err(|error| os(&error))
    }
}

fn write_reported(contents: ClipboardContents) -> Result<(), ClipboardError> {
    let started = start_write(&contents);
    with_board(|board| board.known = contents);
    match started {
        Ok(promise) => {
            wasm_bindgen_futures::spawn_local(async move {
                if let Err(error) = JsFuture::from(promise).await {
                    report(ClipboardOperation::Write, os(&error));
                }
            });
            Ok(())
        }
        Err(error) => {
            report(ClipboardOperation::Write, error.clone());
            Err(error)
        }
    }
}

async fn blob_of(item: &Item, kind: &str) -> Result<Bytes, ClipboardError> {
    let promise = item.get_type(kind).map_err(|error| os(&error))?;
    JsFuture::from(promise)
        .await
        .map(|blob| blob.unchecked_into::<Bytes>())
        .map_err(|error| os(&error))
}

async fn text_of(item: &Item, kind: &str) -> Result<String, ClipboardError> {
    blob_of(item, kind)
        .await?
        .text()
        .await
        .map_err(|error| os(&error))
}

async fn read_item(item: Item) -> Result<ClipboardContents, ClipboardError> {
    let mut contents = ClipboardContents::default();
    for kind in item.types().iter().filter_map(|kind| kind.as_string()) {
        match kind.as_str() {
            PLAIN => contents.text = Some(text_of(&item, PLAIN).await?),
            HTML => contents.html = Some(text_of(&item, HTML).await?),
            image if image.starts_with("image/") && contents.image.is_none() => {
                contents.image = Some(decode(&blob_of(&item, image).await?).await?);
            }
            _ => {}
        }
    }
    Ok(contents)
}

pub(crate) fn read() -> impl Future<Output = Result<ClipboardContents, ClipboardError>> {
    let started = system_clipboard().and_then(|clipboard| {
        let rich = Reflect::has(&clipboard, &"read".into()).unwrap_or(false);
        match rich {
            true => clipboard.read().map(|promise| (promise, true)),
            false => clipboard.read_text().map(|promise| (promise, false)),
        }
        .map_err(|error| os(&error))
    });
    async move {
        let (promise, rich) = started?;
        let resolved = JsFuture::from(promise).await.map_err(|error| os(&error))?;
        let contents = match rich {
            true => {
                let mut merged = ClipboardContents::default();
                for item in Array::from(&resolved).iter() {
                    let read = read_item(item.unchecked_into()).await?;
                    merged = ClipboardContents {
                        text: merged.text.or(read.text),
                        html: merged.html.or(read.html),
                        image: merged.image.or(read.image),
                    };
                }
                merged
            }
            false => ClipboardContents {
                text: resolved.as_string(),
                ..ClipboardContents::default()
            },
        };
        with_board(|board| board.known = contents.clone());
        Ok(contents)
    }
}

async fn decode(blob: &Bytes) -> Result<ClipboardImage, ClipboardError> {
    let bytes = blob.read().await.map_err(|error| os(&error))?;
    let decoded = aqua_media::decode::decode_bytes(&bytes)
        .map_err(|error| ClipboardError::Os(format!("decode {}: {error}", blob.mime())))?;
    ClipboardImage::new(
        decoded.width() as usize,
        decoded.height() as usize,
        decoded.pixels().to_vec(),
    )
}

pub(crate) struct BrowserClipboard;

impl BrowserClipboard {
    fn put(&mut self, contents: ClipboardContents) -> Result<(), ClipboardError> {
        let copying = with_board(|board| match &mut board.phase {
            Phase::Copying { transfer, wrote } if contents.image.is_none() => {
                *wrote = true;
                board.known = contents.clone();
                Some(transfer.clone())
            }
            Phase::Copying { .. } | Phase::Idle => None,
        });
        match copying {
            Some(transfer) => [(PLAIN, &contents.text), (HTML, &contents.html)]
                .into_iter()
                .filter_map(|(format, value)| Some((format, value.as_deref()?)))
                .try_for_each(|(format, value)| transfer.set(format, value))
                .map_err(|error| os(&error)),
            None => write_reported(contents),
        }
    }
}

impl Clipboard for BrowserClipboard {
    fn get_text(&mut self) -> Result<Option<String>, ClipboardError> {
        Ok(with_board(|board| board.known.text.clone()))
    }

    fn set_text(&mut self, text: String) -> Result<(), ClipboardError> {
        self.put(ClipboardContents {
            text: Some(text),
            ..ClipboardContents::default()
        })
    }

    fn clear(&mut self) -> Result<(), ClipboardError> {
        self.set_text(String::new())
    }

    fn get_image(&mut self) -> Result<Option<ClipboardImage>, ClipboardError> {
        Ok(with_board(|board| board.known.image.clone()))
    }

    fn set_image(&mut self, image: ClipboardImage) -> Result<(), ClipboardError> {
        self.put(ClipboardContents {
            image: Some(image),
            ..ClipboardContents::default()
        })
    }

    fn get_html(&mut self) -> Result<Option<String>, ClipboardError> {
        Ok(with_board(|board| board.known.html.clone()))
    }

    fn set_html(&mut self, html: String, text: String) -> Result<(), ClipboardError> {
        self.put(ClipboardContents {
            text: Some(text),
            html: Some(html),
            image: None,
        })
    }
}

pub(super) fn belongs_to_browser(key: &KeyEvent) -> bool {
    crate::keys::conventions().clipboard_command(key).is_some()
}

fn press<A: Application>(state: &mut State<A>, letter: char) {
    let key = KeyEvent {
        key: Key::Char(letter),
        modifiers: crate::keys::primary(),
        repeat: false,
    };
    state.input(InputEvent::KeyDown(key));
    state.input(InputEvent::KeyUp(key));
    state.show_editor();
}

#[derive(Clone, Copy)]
enum Origin {
    Clipboard,
    Drop,
}

struct Pasted {
    text: Option<String>,
    html: Option<String>,
    files: Vec<BrowserFile>,
    origin: Origin,
}

impl Pasted {
    fn of(transfer: &Transfer) -> Result<Self, JsValue> {
        Ok(Self {
            text: transfer.text(PLAIN)?,
            html: transfer.text(HTML)?,
            files: transfer.files().all(),
            origin: Origin::Clipboard,
        })
    }
}

fn deliver<A: Application>(state: &mut State<A>, contents: ClipboardContents, origin: Origin) {
    let previous = with_board(|board| std::mem::replace(&mut board.known, contents));
    press(state, 'v');
    state.reschedule();
    match origin {
        Origin::Clipboard => {}
        Origin::Drop => with_board(|board| board.known = previous),
    }
}

fn paste<A: Application + 'static>(
    state: &mut State<A>,
    weak: &std::rc::Weak<RefCell<State<A>>>,
    pasted: Pasted,
) {
    let Pasted {
        text,
        html,
        files,
        origin,
    } = pasted;
    let (images, others): (Vec<_>, Vec<_>) = files
        .into_iter()
        .partition(|file| file.mime().starts_with("image/"));
    if !others.is_empty() {
        report(
            ClipboardOperation::Read,
            ClipboardError::Unsupported("files other than images"),
        );
    }
    if images.is_empty() {
        let contents = ClipboardContents {
            text,
            html,
            image: None,
        };
        deliver(state, contents, origin);
        return;
    }
    let weak = weak.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let mut contents = ClipboardContents {
            text,
            html,
            image: None,
        };
        for file in images {
            match decode(&file).await {
                Ok(image) => {
                    contents.image = Some(image);
                    if let Some(state) = weak.upgrade() {
                        deliver(
                            &mut state.borrow_mut(),
                            std::mem::take(&mut contents),
                            origin,
                        );
                    }
                }
                Err(error) => report(ClipboardOperation::Read, error),
            }
        }
        if let Some(state) = weak.upgrade()
            && contents.text.is_some()
        {
            deliver(&mut state.borrow_mut(), contents, origin);
        }
    });
}

pub(super) fn insert_drop<A: Application + 'static>(
    state: &mut State<A>,
    weak: &std::rc::Weak<RefCell<State<A>>>,
    drop: PageDrop,
) {
    let text = drop
        .text
        .or_else(|| (!drop.urls.is_empty()).then(|| drop.urls.join("\n")));
    paste(
        state,
        weak,
        Pasted {
            text,
            html: drop.html,
            files: drop.files,
            origin: Origin::Drop,
        },
    );
}

pub(super) fn report_read(reason: String) {
    report(ClipboardOperation::Read, ClipboardError::Os(reason));
}

pub(super) fn listeners<A: Application + 'static>(
    state: &Rc<RefCell<State<A>>>,
) -> Result<Vec<Listener>, JsValue> {
    let target: EventTarget = state.borrow().mirror.host().unchecked_into();
    let weak = Rc::downgrade(state);
    let mut installed = vec![Listener::install(
        &target,
        "paste",
        state,
        move |state, event: Event| {
            let Some(transfer) = event.unchecked_ref::<ClipboardEvent>().data() else {
                report(
                    ClipboardOperation::Read,
                    ClipboardError::Unavailable("paste event without clipboard data"),
                );
                return;
            };
            event.prevent_default();
            match Pasted::of(&transfer) {
                Ok(pasted) => paste(state, &weak, pasted),
                Err(error) => report(ClipboardOperation::Read, os(&error)),
            }
        },
    )?];
    for (name, letter) in [("copy", 'c'), ("cut", 'x')] {
        installed.push(Listener::install(
            &target,
            name,
            state,
            move |state, event: Event| {
                let Some(transfer) = event.unchecked_ref::<ClipboardEvent>().data() else {
                    report(
                        ClipboardOperation::Write,
                        ClipboardError::Unavailable("copy event without clipboard data"),
                    );
                    return;
                };
                with_board(|board| {
                    board.phase = Phase::Copying {
                        transfer,
                        wrote: false,
                    }
                });
                press(state, letter);
                let wrote =
                    with_board(
                        |board| match std::mem::replace(&mut board.phase, Phase::Idle) {
                            Phase::Copying { wrote, .. } => wrote,
                            Phase::Idle => unreachable!("invariant: the copy phase ends only here"),
                        },
                    );
                if wrote {
                    event.prevent_default();
                }
            },
        )?);
    }
    Ok(installed)
}
