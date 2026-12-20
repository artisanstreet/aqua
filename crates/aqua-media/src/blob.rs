use std::cell::RefCell;
use std::collections::HashMap;
use std::io;

use js_sys::{Array, Reflect, Uint8Array};
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::JsFuture;
use web_sys::Blob;

pub type Key = (u64, u64);

thread_local! {
    static BLOBS: RefCell<HashMap<Key, Blob>> = RefCell::new(HashMap::new());
}

fn failure(step: &str, error: JsValue) -> io::Error {
    let message = Reflect::get(&error, &"message".into())
        .map_or_else(|_| error.as_string(), |message| message.as_string())
        .unwrap_or_else(|| format!("{error:?}"));
    io::Error::other(format!("{step}: {message}"))
}

pub fn keep(key: Key, bytes: &[u8]) -> io::Result<()> {
    let parts = Array::of1(&Uint8Array::from(bytes));
    let blob =
        Blob::new_with_u8_array_sequence(&parts).map_err(|error| failure("store blob", error))?;
    BLOBS.with(|blobs| blobs.borrow_mut().insert(key, blob));
    Ok(())
}

pub async fn read(key: Key) -> io::Result<Vec<u8>> {
    let blob = BLOBS
        .with(|blobs| blobs.borrow().get(&key).cloned())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "spilled blob is gone"))?;
    let buffer = JsFuture::from(blob.array_buffer())
        .await
        .map_err(|error| failure("read blob", error))?;
    Ok(Uint8Array::new(&buffer).to_vec())
}

pub fn forget(key: Key) {
    BLOBS.with(|blobs| blobs.borrow_mut().remove(&key));
}
