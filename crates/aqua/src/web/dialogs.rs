use std::future::Future;

use aqua_protocol::{DialogFilter, DialogOutcome};
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::js_sys::{Array, Error, Function, Object, Promise, Reflect, Uint8Array};
use web_sys::{Event, HtmlElement, Window};

use super::picker::accepted;
pub(crate) use super::picker::split_root;
use super::transfer::{describe, BrowserFile, Bytes, FileList};
use super::State;
use crate::services::{FileDialogError, SaveOutcome};
use crate::Application;

pub(crate) const NO_PATHS: &str =
    "browser files have no paths; use DialogService::open_files, save_file or pick_folder";

const REVOKE_AFTER_MILLIS: i32 = 60_000;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(extends = web_sys::HtmlInputElement, js_name = HTMLInputElement)]
    type FileInput;

    #[wasm_bindgen(method, getter)]
    fn files(this: &FileInput) -> Option<FileList>;

    #[wasm_bindgen(js_name = Window)]
    type SavingWindow;

    #[wasm_bindgen(method, catch, js_name = showSaveFilePicker)]
    fn save_picker(this: &SavingWindow, options: &Object) -> Result<Promise, JsValue>;

    type FileHandle;

    #[wasm_bindgen(method, catch, js_name = createWritable)]
    fn writable(this: &FileHandle) -> Result<Promise, JsValue>;

    type FileStream;

    #[wasm_bindgen(method, catch)]
    fn write(this: &FileStream, contents: &Uint8Array) -> Result<Promise, JsValue>;

    #[wasm_bindgen(method, catch)]
    fn close(this: &FileStream) -> Result<Promise, JsValue>;

    #[wasm_bindgen(js_namespace = URL, js_name = createObjectURL, catch)]
    fn object_url(blob: &Bytes) -> Result<String, JsValue>;

    #[wasm_bindgen(js_namespace = URL, js_name = revokeObjectURL)]
    fn revoke_url(url: &str);
}

#[derive(Clone, Copy)]
pub(crate) enum Choice {
    Files { multiple: bool },
    Folder,
}

fn browser() -> Result<Window, JsValue> {
    web_sys::window().ok_or_else(|| JsValue::from_str("Aqua requires a browser window"))
}

fn extensions(filters: &[DialogFilter]) -> Vec<String> {
    accepted(
        filters
            .iter()
            .flat_map(|filter| filter.extensions.iter().map(String::as_str)),
    )
}

fn failure(error: JsValue) -> FileDialogError {
    FileDialogError::Native(describe(&error))
}

fn start_choice(
    filters: &[DialogFilter],
    choice: Choice,
) -> Result<(FileInput, Promise), FileDialogError> {
    let browser = browser().map_err(failure)?;
    let document = browser.document().ok_or(FileDialogError::Unsupported(
        "the browser window has no document",
    ))?;
    let input: FileInput = document
        .create_element("input")
        .map_err(failure)?
        .unchecked_into();
    input.set_attribute("type", "file").map_err(failure)?;
    let supports = |name: &str| Reflect::has(&input, &name.into()).map_err(failure);
    if !supports("oncancel")? {
        return Err(FileDialogError::Unsupported(
            "this browser cannot report file dialog cancellation",
        ));
    }
    match choice {
        Choice::Files { multiple } => {
            input
                .set_attribute("accept", &extensions(filters).join(","))
                .map_err(failure)?;
            if multiple {
                input.set_attribute("multiple", "").map_err(failure)?;
            }
        }
        Choice::Folder => {
            if !supports("webkitdirectory")? {
                return Err(FileDialogError::Unsupported(
                    "this browser cannot pick a folder",
                ));
            }
            input
                .set_attribute("webkitdirectory", "")
                .map_err(failure)?;
        }
    }
    let answered = Promise::new(&mut |resolve: Function, reject| {
        for event in ["change", "cancel"] {
            if let Err(error) = input.add_event_listener_with_callback(event, &resolve) {
                reject
                    .call1(&JsValue::UNDEFINED, &error)
                    .expect("invariant: a promise reject function does not throw");
                break;
            }
        }
    });
    if supports("showPicker")? {
        input.show_picker().map_err(failure)?;
    } else {
        let activation =
            Reflect::get(&browser.navigator(), &"userActivation".into()).map_err(failure)?;
        if !activation.is_undefined()
            && Reflect::get(&activation, &"isActive".into())
                .map_err(failure)?
                .is_falsy()
        {
            return Err(FileDialogError::Unsupported(
                "this browser requires a user gesture to pick files",
            ));
        }
        input.unchecked_ref::<HtmlElement>().click();
    }
    Ok((input, answered))
}

pub(crate) fn choose(
    filters: &[DialogFilter],
    choice: Choice,
) -> impl Future<Output = Result<Vec<BrowserFile>, FileDialogError>> + use<> {
    let started = start_choice(filters, choice);
    async move {
        let (input, answered) = started?;
        let event: Event = JsFuture::from(answered)
            .await
            .map_err(failure)?
            .unchecked_into();
        if event.type_() == "cancel" {
            return Ok(Vec::new());
        }
        input
            .files()
            .map(|files| files.all())
            .ok_or(FileDialogError::Unsupported(
                "this browser cannot read selected files",
            ))
    }
}

enum Saving {
    Picker(Promise),
    Download(SaveOutcome),
}

fn start_save(
    filters: &[DialogFilter],
    name: &str,
    contents: &Uint8Array,
) -> Result<Saving, JsValue> {
    let browser = browser()?;
    match Reflect::has(&browser, &"showSaveFilePicker".into())? {
        true => browser
            .unchecked_ref::<SavingWindow>()
            .save_picker(&save_options(filters, name)?)
            .map(Saving::Picker),
        false => {
            download(&browser, name, contents).map(|()| Saving::Download(SaveOutcome::Downloaded))
        }
    }
}

fn save_options(filters: &[DialogFilter], name: &str) -> Result<Object, JsValue> {
    let options = Object::new();
    Reflect::set(&options, &"suggestedName".into(), &name.into())?;
    let extensions = extensions(filters);
    if !extensions.is_empty() {
        let accept = Object::new();
        let list: Array = extensions.iter().map(JsValue::from).collect();
        Reflect::set(&accept, &"application/octet-stream".into(), &list)?;
        let kind = Object::new();
        let label = filters
            .iter()
            .map(|filter| filter.label.as_str())
            .filter(|label| !label.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        Reflect::set(&kind, &"description".into(), &label.into())?;
        Reflect::set(&kind, &"accept".into(), &accept)?;
        Reflect::set(&options, &"types".into(), &Array::of1(&kind))?;
    }
    Ok(options)
}

fn download(browser: &Window, name: &str, contents: &Uint8Array) -> Result<(), JsValue> {
    let url = object_url(&Bytes::new(&Array::of1(contents), &Object::new())?)?;
    let document = browser
        .document()
        .ok_or_else(|| JsValue::from_str("the browser window has no document"))?;
    let anchor = document.create_element("a")?;
    anchor.set_attribute("href", &url)?;
    anchor.set_attribute("download", name)?;
    anchor.unchecked_ref::<HtmlElement>().click();
    let revoke = Closure::once_into_js(move || revoke_url(&url));
    browser.set_timeout_with_callback_and_timeout_and_arguments_0(
        revoke.unchecked_ref(),
        REVOKE_AFTER_MILLIS,
    )?;
    Ok(())
}

async fn write_picked(picked: Promise, contents: Uint8Array) -> Result<SaveOutcome, JsValue> {
    let handle: FileHandle = match JsFuture::from(picked).await {
        Ok(handle) => handle.unchecked_into(),
        Err(error) if dismissed(&error) => return Ok(SaveOutcome::Dismissed),
        Err(error) => return Err(error),
    };
    let stream: FileStream = JsFuture::from(handle.writable()?).await?.unchecked_into();
    JsFuture::from(stream.write(&contents)?).await?;
    JsFuture::from(stream.close()?).await?;
    Ok(SaveOutcome::Saved)
}

fn dismissed(error: &JsValue) -> bool {
    error
        .dyn_ref::<Error>()
        .is_some_and(|error| error.name() == "AbortError")
}

pub(crate) fn save(
    filters: &[DialogFilter],
    name: &str,
    contents: Vec<u8>,
) -> impl Future<Output = Result<SaveOutcome, JsValue>> + use<> {
    let contents = Uint8Array::from(contents.as_slice());
    let started = start_save(filters, name, &contents);
    async move {
        match started? {
            Saving::Picker(picked) => write_picked(picked, contents).await,
            Saving::Download(outcome) => Ok(outcome),
        }
    }
}

pub(super) fn refuse_path_dialogs<A: Application>(state: &mut State<A>) {
    while let Some((id, request, _)) = state.aqua.dialogs.pop_front() {
        state.aqua.dispatch_dialog(
            &mut state.app,
            id,
            request,
            DialogOutcome::Failed(NO_PATHS.to_owned()),
        );
    }
}
