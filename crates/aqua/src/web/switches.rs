use std::collections::BTreeMap;
use std::sync::OnceLock;

use wasm_bindgen::{JsCast, JsValue};

pub const CONFIG_GLOBAL: &str = "AQUA_ENV";
pub const PREFIX: &str = "AQUA_";

static SWITCHES: OnceLock<BTreeMap<String, String>> = OnceLock::new();

pub fn get(name: &str) -> Option<String> {
    SWITCHES.get_or_init(load).get(name).cloned()
}

fn load() -> BTreeMap<String, String> {
    let mut switches = BTreeMap::new();
    configured(&mut switches);
    queried(&mut switches);
    switches
}

fn warn(text: &str) {
    web_sys::console::warn_1(&JsValue::from_str(text));
}

fn value_of(value: &JsValue) -> Option<String> {
    value
        .as_string()
        .or_else(|| value.as_f64().map(|number| number.to_string()))
        .or_else(|| value.as_bool().map(|flag| u8::from(flag).to_string()))
}

fn configured(switches: &mut BTreeMap<String, String>) {
    let config = match js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str(CONFIG_GLOBAL)) {
        Ok(config) => config,
        Err(error) => {
            web_sys::console::warn_2(
                &JsValue::from_str(&format!("aqua: globalThis.{CONFIG_GLOBAL} is unreadable")),
                &error,
            );
            return;
        }
    };
    if config.is_undefined() || config.is_null() {
        return;
    }
    let Some(object) = config.dyn_ref::<js_sys::Object>() else {
        warn(&format!(
            "aqua: globalThis.{CONFIG_GLOBAL} must be an object of switch names to values, not a {}",
            config.js_typeof().as_string().unwrap_or_default()
        ));
        return;
    };
    for entry in js_sys::Object::entries(object).iter() {
        let entry = entry.unchecked_into::<js_sys::Array>();
        let name = entry
            .get(0)
            .as_string()
            .expect("invariant: Object.entries yields string keys");
        match value_of(&entry.get(1)) {
            Some(value) => {
                switches.insert(name, value);
            }
            None => warn(&format!(
                "aqua: globalThis.{CONFIG_GLOBAL}.{name} is ignored: switches are strings, numbers or booleans"
            )),
        }
    }
}

fn queried(switches: &mut BTreeMap<String, String>) {
    let Some(browser) = web_sys::window() else {
        return;
    };
    let search = match browser.location().search() {
        Ok(search) => search,
        Err(error) => {
            web_sys::console::warn_2(
                &JsValue::from_str("aqua: the page URL is unreadable; URL switches are ignored"),
                &error,
            );
            return;
        }
    };
    let params = match web_sys::UrlSearchParams::new_with_str(&search) {
        Ok(params) => params,
        Err(error) => {
            web_sys::console::warn_2(
                &JsValue::from_str("aqua: the page query does not parse; URL switches are ignored"),
                &error,
            );
            return;
        }
    };
    let entries = js_sys::try_iter(params.as_ref())
        .expect("invariant: URLSearchParams is iterable")
        .expect("invariant: URLSearchParams is iterable");
    for entry in entries {
        let entry = entry
            .expect("invariant: URLSearchParams iteration does not throw")
            .unchecked_into::<js_sys::Array>();
        let name = entry
            .get(0)
            .as_string()
            .expect("invariant: URLSearchParams yields string names");
        if name.starts_with(PREFIX) {
            let value = entry
                .get(1)
                .as_string()
                .expect("invariant: URLSearchParams yields string values");
            switches.insert(name, value);
        }
    }
}
