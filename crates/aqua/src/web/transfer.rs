use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::js_sys::{Array, Error, Promise, Uint8Array};

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(extends = web_sys::Event, js_name = ClipboardEvent)]
    pub(crate) type ClipboardEvent;

    #[wasm_bindgen(method, getter, js_name = clipboardData)]
    pub(crate) fn data(this: &ClipboardEvent) -> Option<Transfer>;

    #[wasm_bindgen(extends = web_sys::MouseEvent, js_name = DragEvent)]
    pub(crate) type DragEvent;

    #[wasm_bindgen(method, getter, js_name = dataTransfer)]
    pub(crate) fn data(this: &DragEvent) -> Option<Transfer>;

    #[wasm_bindgen(js_name = DataTransfer)]
    #[derive(Clone)]
    pub(crate) type Transfer;

    #[wasm_bindgen(method, getter)]
    pub(crate) fn types(this: &Transfer) -> Array;

    #[wasm_bindgen(method, catch, js_name = getData)]
    pub(crate) fn get(this: &Transfer, format: &str) -> Result<String, JsValue>;

    #[wasm_bindgen(method, catch, js_name = setData)]
    pub(crate) fn set(this: &Transfer, format: &str, value: &str) -> Result<(), JsValue>;

    #[wasm_bindgen(method, getter)]
    pub(crate) fn files(this: &Transfer) -> FileList;

    #[wasm_bindgen(method, setter, js_name = dropEffect)]
    pub(crate) fn set_drop_effect(this: &Transfer, effect: &str);

    #[wasm_bindgen(js_name = FileList)]
    pub(crate) type FileList;

    #[wasm_bindgen(method, getter)]
    pub(crate) fn length(this: &FileList) -> u32;

    #[wasm_bindgen(method)]
    pub(crate) fn item(this: &FileList, index: u32) -> Option<BrowserFile>;

    #[wasm_bindgen(js_name = Blob)]
    #[derive(Clone)]
    pub(crate) type Bytes;

    #[wasm_bindgen(constructor, catch, js_class = "Blob")]
    pub(crate) fn new(parts: &Array, options: &JsValue) -> Result<Bytes, JsValue>;

    #[wasm_bindgen(method, getter, js_name = type)]
    pub(crate) fn mime(this: &Bytes) -> String;

    #[wasm_bindgen(method, getter)]
    pub(crate) fn size(this: &Bytes) -> f64;

    #[wasm_bindgen(method, js_name = arrayBuffer)]
    fn array_buffer(this: &Bytes) -> Promise;

    #[wasm_bindgen(method, js_name = text)]
    fn text_promise(this: &Bytes) -> Promise;

    #[wasm_bindgen(extends = Bytes, js_name = File)]
    #[derive(Clone)]
    pub(crate) type BrowserFile;

    #[wasm_bindgen(method, getter)]
    pub(crate) fn name(this: &BrowserFile) -> String;

    #[wasm_bindgen(method, getter, js_name = webkitRelativePath)]
    pub(crate) fn relative_path(this: &BrowserFile) -> String;
}

impl FileList {
    pub(crate) fn all(&self) -> Vec<BrowserFile> {
        (0..self.length())
            .filter_map(|index| self.item(index))
            .collect()
    }
}

impl Bytes {
    pub(crate) fn of_text(text: &str, mime: &str) -> Result<Self, JsValue> {
        let options = web_sys::js_sys::Object::new();
        web_sys::js_sys::Reflect::set(&options, &"type".into(), &mime.into())?;
        Self::new(&Array::of1(&text.into()), &options)
    }

    pub(crate) async fn read(&self) -> Result<Vec<u8>, JsValue> {
        let buffer = JsFuture::from(self.array_buffer()).await?;
        Ok(Uint8Array::new(&buffer).to_vec())
    }

    pub(crate) async fn text(&self) -> Result<String, JsValue> {
        JsFuture::from(self.text_promise())
            .await?
            .as_string()
            .ok_or_else(|| JsValue::from_str("Blob.text() resolved to a non-string"))
    }
}

impl Transfer {
    pub(crate) fn text(&self, format: &str) -> Result<Option<String>, JsValue> {
        self.get(format)
            .map(|value| Some(value).filter(|value| !value.is_empty()))
    }
}

pub(crate) fn describe(error: &JsValue) -> String {
    match error.dyn_ref::<Error>() {
        Some(error) => format!(
            "{}: {}",
            String::from(error.name()),
            String::from(error.message())
        ),
        None => error.as_string().unwrap_or_else(|| format!("{error:?}")),
    }
}
