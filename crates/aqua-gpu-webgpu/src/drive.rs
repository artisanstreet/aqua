use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

const POLL_MILLISECONDS: i32 = 1;

async fn next_task() {
    let window = web_sys::window().expect("invariant: Aqua draws from a browser window");
    let promise = web_sys::js_sys::Promise::new(&mut |resolve, _| {
        window
            .set_timeout_with_callback_and_timeout_and_arguments_0(
                resolve.unchecked_ref(),
                POLL_MILLISECONDS,
            )
            .expect("invariant: a live window accepts timers");
    });
    JsFuture::from(promise)
        .await
        .expect("invariant: a timer promise is only ever resolved");
}

pub fn until_idle(device: wgpu::Device) {
    wasm_bindgen_futures::spawn_local(async move {
        loop {
            next_task().await;
            match device.poll(wgpu::PollType::Poll) {
                Ok(status) if status.is_queue_empty() => return,
                Ok(_) => {}
                Err(error) => unreachable!("invariant: polling once never waits: {error}"),
            }
        }
    });
}
