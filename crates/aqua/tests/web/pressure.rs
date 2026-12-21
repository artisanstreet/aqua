use std::time::Duration;

use aqua::render::pressure::{simulate_low_memory, MemoryPressure};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_test::wasm_bindgen_test;

fn heap(used: f64, limit: f64) {
    let performance = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("performance"))
        .expect("the runtime has a performance object");
    let memory = js_sys::Object::new();
    js_sys::Reflect::set(&memory, &JsValue::from_str("usedJSHeapSize"), &used.into())
        .expect("the heap sample accepts usedJSHeapSize");
    js_sys::Reflect::set(
        &memory,
        &JsValue::from_str("jsHeapSizeLimit"),
        &limit.into(),
    )
    .expect("the heap sample accepts jsHeapSizeLimit");
    let descriptor = js_sys::Object::new();
    js_sys::Reflect::set(&descriptor, &JsValue::from_str("value"), &memory)
        .expect("the descriptor accepts a value");
    js_sys::Reflect::set(
        &descriptor,
        &JsValue::from_str("configurable"),
        &JsValue::TRUE,
    )
    .expect("the descriptor accepts configurable");
    js_sys::Object::define_property(
        performance.unchecked_ref::<js_sys::Object>(),
        &JsValue::from_str("memory"),
        &descriptor,
    );
}

#[wasm_bindgen_test]
fn a_heap_near_its_limit_trims_once_per_episode() {
    simulate_low_memory(false);
    heap(100.0, 4_096.0);
    let mut pressure = MemoryPressure::new();
    let start = web_time::Instant::now();
    let at = |seconds: u64| start + Duration::from_secs(seconds);
    assert!(!pressure.rising_edge(at(0)));
    heap(4_000.0, 4_096.0);
    assert!(pressure.rising_edge(at(2)), "a nearly full heap trims");
    assert!(!pressure.rising_edge(at(4)), "a full heap trims once");
    heap(1_000.0, 4_096.0);
    assert!(!pressure.rising_edge(at(6)), "the hold keeps the episode");
    assert!(!pressure.rising_edge(at(8)), "two quiet windows end it");
    heap(4_090.0, 4_096.0);
    assert!(pressure.rising_edge(at(10)), "the next episode trims again");
}
