use std::env::VarError;

use wasm_bindgen::JsValue;
use wasm_bindgen_test::wasm_bindgen_test;

fn configure(entries: &[(&str, JsValue)]) {
    let config = js_sys::Object::new();
    for (name, value) in entries {
        js_sys::Reflect::set(&config, &JsValue::from_str(name), value)
            .expect("the config object accepts the switch");
    }
    js_sys::Reflect::set(&js_sys::global(), &JsValue::from_str("AQUA_ENV"), &config)
        .expect("globalThis accepts AQUA_ENV");
}

#[wasm_bindgen_test]
fn switches_set_on_the_page_reach_the_runtime() {
    configure(&[
        ("AQUA_DEBUG_PANEL", JsValue::from_str("1")),
        ("AQUA_SMOKE_FRAMES", JsValue::from_f64(120.0)),
        ("AQUA_PROFILE", JsValue::TRUE),
        ("AQUA_FRAME_STATS", JsValue::FALSE),
        ("AQUA_OBJECT", js_sys::Object::new().into()),
    ]);
    assert_eq!(aqua::switches::var("AQUA_DEBUG_PANEL"), Ok("1".into()));
    assert_eq!(aqua::switches::var("AQUA_SMOKE_FRAMES"), Ok("120".into()));
    assert_eq!(aqua::switches::var("AQUA_PROFILE"), Ok("1".into()));
    assert_eq!(aqua::switches::var("AQUA_FRAME_STATS"), Ok("0".into()));
    assert_eq!(
        aqua::switches::var("AQUA_OBJECT"),
        Err(VarError::NotPresent)
    );
    assert_eq!(aqua::switches::var("AQUA_UNSET"), Err(VarError::NotPresent));
    assert!(aqua::debug::requested());
}
