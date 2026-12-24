use std::sync::Once;

use wasm_bindgen::JsValue;

pub fn line(text: &str) {
    web_sys::console::log_1(&JsValue::from_str(text));
}

pub fn install_panic_hook() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            web_sys::console::error_2(
                &JsValue::from_str(&format!("aqua panicked: {info}")),
                &js_sys::Error::new("panic stack"),
            );
        }));
    });
}
